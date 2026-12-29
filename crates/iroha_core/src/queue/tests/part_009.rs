#[test]
fn enforce_lane_teu_limits_defers_when_capacity_exceeded() {
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    // Prepare a representative transaction so we can size the lane capacity to its TEU weight.
    let first_tx = accepted_tx_by_someone(&time_source);
    let lane_capacity = Queue::compute_teu_weight(&first_tx);
    assert!(
        lane_capacity > 0,
        "expected positive TEU weight for sample transaction"
    );

    let test_lane = LaneId::new(7);
    let test_dataspace = DataSpaceId::new(1);
    install_test_nexus_routes(&mut state, &[(test_lane, test_dataspace)]);
    let state = Arc::new(state);
    let router: Arc<dyn LaneRouter> = static_router(test_lane, test_dataspace);
    let scheduling = LaneSchedulingLimits::new(lane_capacity, 0);
    let queue_inner = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router,
        &[(test_lane, test_dataspace)],
    );
    let queue = Arc::new(queue_inner);

    let first_hash = first_tx.as_ref().hash();
    queue
        .push(first_tx, state.view())
        .expect("first push should succeed");

    let second_tx = accepted_tx_by_someone(&time_source);
    let second_hash = second_tx.as_ref().hash();
    queue
        .push(second_tx, state.view())
        .expect("second push should succeed");
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
    assert_eq!(
        guards.len(),
        2,
        "expected both transactions before TEU gating"
    );
    *queue.nexus_limits.write() = QueueLimits {
        fallback: scheduling,
        per_lane: BTreeMap::from([(test_lane, scheduling)]),
    };

    let mut deferred = queue.enforce_lane_teu_limits(&mut guards);
    assert_eq!(
        guards.len(),
        1,
        "only one transaction should remain after enforcement"
    );
    assert_eq!(deferred.len(), 1, "one transaction should be deferred");
    assert_eq!(
        guards[0].as_ref().hash(),
        first_hash,
        "first transaction should remain executable"
    );
    assert_eq!(
        deferred[0].as_ref().hash(),
        second_hash,
        "second transaction should be deferred"
    );
    assert_eq!(guards[0].routing().lane_id, test_lane);

    drop(guards);
    *queue.nexus_limits.write() = QueueLimits::from_nexus(&state.nexus_snapshot());
    queue
        .return_transaction_guards(&mut deferred, state.as_ref())
        .expect("returning deferred guard should succeed once capacity resets");

    let next = queue.collect_transactions_for_block(&state.view(), nonzero!(1usize));
    assert_eq!(
        next.len(),
        1,
        "deferred transaction should be available next slot"
    );
    assert_eq!(next[0].as_ref().hash(), second_hash);
}

#[test]
fn enforce_lane_teu_limits_with_routing_plans_preserves_guard_ownership() {
    let mut state = test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let (account_id, key_pair) = gen_account_in("wonderland");
    let first_tx = accepted_tx_with(
        account_id.clone(),
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "teu requeue first".into(),
        ))],
        Metadata::default(),
    );
    let lane_capacity = Queue::compute_teu_weight(&first_tx);
    assert!(
        lane_capacity > 0,
        "expected positive TEU weight for sample transaction"
    );

    let test_lane = LaneId::new(9);
    let test_dataspace = DataSpaceId::new(3);
    let (lane_catalog, dataspace_catalog) =
        Queue::test_catalogs_for_routes(&[(test_lane, test_dataspace)]);
    let mut lanes = lane_catalog.lanes().to_vec();
    lanes
        .iter_mut()
        .find(|lane| lane.id == test_lane)
        .expect("test lane should exist")
        .metadata
        .insert(
            "scheduler.teu_capacity".to_string(),
            lane_capacity.to_string(),
        );
    let lane_catalog = LaneCatalog::new(lane_catalog.lane_count(), lanes).expect("lane catalog");
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = lane_catalog;
    nexus.dataspace_catalog = (*dataspace_catalog).clone();
    zero_nexus_fees(&mut nexus);
    nexus.routing_policy.default_lane = test_lane;
    nexus.routing_policy.default_dataspace = test_dataspace;
    state.set_nexus(nexus).expect("set Nexus config");
    let state = Arc::new(state);
    let queue = Arc::new(Queue::test(config_factory(), &time_source));

    let first_hash = first_tx.as_ref().hash();
    queue
        .push(first_tx, state.view())
        .expect("first push should succeed");

    time_handle.advance(Duration::from_millis(1));
    let second_tx = accepted_tx_with(
        account_id,
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "teu requeue second".into(),
        ))],
        Metadata::default(),
    );
    let second_hash = second_tx.as_ref().hash();
    queue
        .push(second_tx, state.view())
        .expect("second push should succeed");

    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
    assert_eq!(guards.len(), 2, "expected both transactions before gating");

    let mut consumed = BTreeMap::new();
    let mut deferred = queue
        .enforce_lane_teu_limits_with_consumption_and_routing_plans(&mut guards, &mut consumed);
    assert_eq!(guards.len(), 1, "one transaction should remain");
    assert_eq!(deferred.len(), 1, "one transaction should defer");
    assert_eq!(
        guards[0].as_ref().hash(),
        first_hash,
        "first transaction should remain executable"
    );

    let deferred_tx = deferred[0].clone_accepted();
    let deferred_plan = deferred[0].routing_plan();
    let deferred_routing = deferred_plan.coordinator_route();
    assert_eq!(deferred_tx.as_ref().hash(), second_hash);
    assert_eq!(deferred_routing.lane_id, test_lane);
    assert_eq!(deferred_routing.dataspace_id, test_dataspace);

    drop(guards);
    queue
        .return_transaction_guards(&mut deferred, state.as_ref())
        .expect("deferred guard should return atomically");

    let next = queue.collect_transactions_for_block(&state.view(), nonzero!(1usize));
    assert_eq!(next.len(), 1, "deferred transaction should be queued next");
    assert_eq!(next[0].as_ref().hash(), second_hash);
}

#[test]
fn enforce_lane_teu_limits_preserves_native_amx_requeue_plan() {
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let first_fixture = native_amx_participant_drift_fixture(&time_source, true);
    time_handle.advance(Duration::from_millis(1));
    let second_fixture = native_amx_participant_drift_fixture(&time_source, true);
    let mut state = first_fixture.state;
    let first_tx = first_fixture.tx;
    let second_tx = second_fixture.tx;
    let second_authority = second_tx
        .external()
        .expect("Native AMX fixture transaction should be external")
        .authority()
        .clone();
    register_test_authority(&mut state, &second_authority);
    let first_plan = first_fixture.current_plan;
    let second_plan = second_fixture.current_plan;
    let coordinator = first_plan.coordinator_route();
    assert_eq!(coordinator, second_plan.coordinator_route());
    assert!(matches!(second_plan, RoutingPlan::NativeAmx(_)));

    let first_teu = Queue::compute_teu_weight(&first_tx);
    assert!(first_teu > 0, "expected positive TEU weight");
    {
        let nexus = state.nexus.get_mut();
        zero_nexus_fees(nexus);
        let mut lanes = nexus.lane_catalog.lanes().to_vec();
        lanes
            .iter_mut()
            .find(|lane| lane.id == coordinator.lane_id)
            .expect("coordinator lane should exist")
            .metadata
            .insert("scheduler.teu_capacity".to_string(), first_teu.to_string());
        nexus.lane_catalog =
            LaneCatalog::new(nexus.lane_catalog.lane_count(), lanes).expect("lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }
    let state = Arc::new(state);
    let queue = Arc::new(Queue::test(config_factory(), &time_source));

    let first_hash = first_tx.hash();
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            first_tx,
            state.as_ref(),
            first_plan,
            None,
        )
        .expect("first Native AMX transaction should enqueue");
    let second_hash = second_tx.hash();
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            second_tx,
            state.as_ref(),
            second_plan.clone(),
            None,
        )
        .expect("second Native AMX transaction should enqueue");
    assert_eq!(
        queue
            .queue_limits()
            .for_lane(coordinator.lane_id)
            .teu_capacity,
        first_teu
    );

    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
    assert_eq!(guards.len(), 2, "expected both transactions before gating");

    let mut consumed = BTreeMap::new();
    let mut deferred = queue
        .enforce_lane_teu_limits_with_consumption_and_routing_plans(&mut guards, &mut consumed);
    assert_eq!(guards.len(), 1, "one Native AMX transaction should remain");
    assert_eq!(deferred.len(), 1, "one Native AMX transaction should defer");
    assert_eq!(guards[0].as_ref().hash(), first_hash);

    let deferred_tx = deferred[0].clone_accepted();
    let deferred_plan = deferred[0].routing_plan();
    assert_eq!(deferred_tx.as_ref().hash(), second_hash);
    assert_eq!(
        deferred_plan, second_plan,
        "TEU deferral must preserve the full Native AMX routing plan"
    );
    assert!(matches!(deferred_plan, RoutingPlan::NativeAmx(_)));

    drop(guards);
    queue
        .return_transaction_guards(&mut deferred, state.as_ref())
        .expect("deferred Native AMX guard should return atomically");

    let next = queue.collect_transactions_for_block(&state.view(), nonzero!(1usize));
    assert_eq!(
        next.len(),
        1,
        "deferred Native AMX transaction should requeue"
    );
    assert_eq!(next[0].as_ref().hash(), second_hash);
    assert_eq!(next[0].routing_plan(), second_plan);
}

#[test]
fn overweight_lane_not_starved_when_not_first_in_batch() {
    struct SequenceRouter {
        decisions: parking_lot::Mutex<Vec<RoutingDecision>>,
    }

    impl LaneRouter for SequenceRouter {
        fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
            let mut decisions = self.decisions.lock();
            decisions.remove(0)
        }
    }

    let lane_a = LaneId::new(1);
    let lane_b = LaneId::new(2);
    let dataspace_a = DataSpaceId::new(11);
    let dataspace_b = DataSpaceId::new(12);

    let mut state = test_state();
    install_test_nexus_routes(&mut state, &[(lane_a, dataspace_a), (lane_b, dataspace_b)]);
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let first_tx = accepted_tx_by_someone(&time_source);
    let second_tx = accepted_tx_by_someone(&time_source);
    let overweight_teu = Queue::compute_teu_weight(&second_tx);
    assert!(overweight_teu > 1, "expected non-trivial TEU weight");

    let lane_a_limits = LaneSchedulingLimits::new(overweight_teu.saturating_mul(2), 0);
    let lane_b_bounds = LaneSchedulingLimits::new(overweight_teu.saturating_sub(1), 0);

    let router: Arc<dyn LaneRouter> = Arc::new(SequenceRouter {
        decisions: parking_lot::Mutex::new(vec![
            RoutingDecision::new(lane_a, dataspace_a),
            RoutingDecision::new(lane_b, dataspace_b),
            RoutingDecision::new(lane_a, dataspace_a),
            RoutingDecision::new(lane_b, dataspace_b),
        ]),
    });

    let queue_inner = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router,
        &[(lane_a, dataspace_a), (lane_b, dataspace_b)],
    );
    let queue = Arc::new(queue_inner);

    queue
        .push(first_tx, state.view())
        .expect("lane A push should succeed");
    queue
        .push(second_tx, state.view())
        .expect("lane B push should succeed");

    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
    assert_eq!(guards.len(), 2, "expected both transactions before gating");
    *queue.nexus_limits.write() = QueueLimits {
        fallback: lane_b_bounds,
        per_lane: BTreeMap::from([(lane_a, lane_a_limits), (lane_b, lane_b_bounds)]),
    };

    let mut consumed = BTreeMap::new();
    let deferred = queue.enforce_lane_teu_limits_with_consumption(&mut guards, &mut consumed);

    assert!(
        deferred.is_empty(),
        "overweight transaction for lane B must not be starved"
    );
    assert!(
        guards.iter().any(|guard| guard.routing().lane_id == lane_b),
        "lane B transaction should be retained"
    );
}

#[test]
fn enforce_lane_teu_limits_with_consumption_respects_existing_usage() {
    let test_lane = LaneId::new(11);
    let test_dataspace = DataSpaceId::new(5);
    let mut state = test_state();
    install_test_nexus_routes(&mut state, &[(test_lane, test_dataspace)]);
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let first_tx = accepted_tx_by_someone(&time_source);
    let lane_capacity = Queue::compute_teu_weight(&first_tx);
    assert!(lane_capacity > 0, "expected positive TEU weight");

    let router: Arc<dyn LaneRouter> = static_router(test_lane, test_dataspace);
    let scheduling = LaneSchedulingLimits::new(lane_capacity, 0);
    let queue_inner = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router,
        &[(test_lane, test_dataspace)],
    );
    let queue = Arc::new(queue_inner);

    queue
        .push(first_tx, state.view())
        .expect("first push should succeed");

    let second_tx = accepted_tx_by_someone(&time_source);
    queue
        .push(second_tx, state.view())
        .expect("second push should succeed");

    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
    assert_eq!(guards.len(), 2, "expected both transactions before gating");
    *queue.nexus_limits.write() = QueueLimits {
        fallback: scheduling,
        per_lane: BTreeMap::from([(test_lane, scheduling)]),
    };

    let mut consumed = BTreeMap::new();
    consumed.insert(test_lane, lane_capacity);
    let deferred = queue.enforce_lane_teu_limits_with_consumption(&mut guards, &mut consumed);

    assert!(guards.is_empty(), "all transactions should be deferred");
    assert_eq!(deferred.len(), 2, "both transactions should defer");
    assert_eq!(
        consumed.get(&test_lane),
        Some(&lane_capacity),
        "lane consumption should remain capped at the configured capacity"
    );
}

#[test]
fn enforce_lane_teu_limits_is_deterministic_across_guard_order() {
    fn run_with_order<F>(
        mut reorder: F,
        first_tx: &AcceptedTransaction<'static>,
        second_tx: &AcceptedTransaction<'static>,
    ) -> (Vec<SignedTxHash>, Vec<SignedTxHash>)
    where
        F: FnMut(&mut Vec<TransactionGuard>),
    {
        let test_lane = LaneId::new(17);
        let test_dataspace = DataSpaceId::new(4);
        let mut state = test_state();
        install_test_nexus_routes(&mut state, &[(test_lane, test_dataspace)]);
        let state = Arc::new(state);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

        let lane_capacity = Queue::compute_teu_weight(first_tx);
        assert!(lane_capacity > 0, "expected positive TEU weight");

        let router: Arc<dyn LaneRouter> = static_router(test_lane, test_dataspace);
        let scheduling = LaneSchedulingLimits::new(lane_capacity, 0);
        let queue_inner = Queue::test_with_router_for_routes(
            config_factory(),
            &time_source,
            router,
            &[(test_lane, test_dataspace)],
        );
        let queue = Arc::new(queue_inner);

        queue
            .push(first_tx.clone(), state.view())
            .expect("first push should succeed");
        queue
            .push(second_tx.clone(), state.view())
            .expect("second push should succeed");

        let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
        assert_eq!(guards.len(), 2, "expected both transactions before gating");
        reorder(&mut guards);
        *queue.nexus_limits.write() = QueueLimits {
            fallback: scheduling,
            per_lane: BTreeMap::from([(test_lane, scheduling)]),
        };

        let mut consumed = BTreeMap::new();
        let deferred = queue.enforce_lane_teu_limits_with_consumption(&mut guards, &mut consumed);

        let retained_hashes = guards
            .iter()
            .map(|guard| guard.tx.as_ref().hash())
            .collect::<Vec<_>>();
        let deferred_hashes = deferred
            .iter()
            .map(|guard| guard.as_ref().hash())
            .collect::<Vec<_>>();
        (retained_hashes, deferred_hashes)
    }

    let (_seed_handle, seed_time_source) = TimeSource::new_mock(Duration::default());
    let (account_id, key_pair) = gen_account_in("wonderland");
    let first_template = accepted_tx_by(account_id.clone(), &key_pair, &seed_time_source);
    let second_template = accepted_tx_by(account_id, &key_pair, &seed_time_source);

    let (retained_normal, deferred_normal) =
        run_with_order(|_| {}, &first_template, &second_template);
    let (retained_reversed, deferred_reversed) =
        run_with_order(|guards| guards.reverse(), &first_template, &second_template);
    assert_eq!(
        retained_normal, retained_reversed,
        "lane gating should retain the same transactions regardless of guard order"
    );
    assert_eq!(
        deferred_normal, deferred_reversed,
        "lane gating should defer the same transactions regardless of guard order"
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn enforce_lane_teu_limits_updates_telemetry_counters() {
    let test_lane = LaneId::new(11);
    let test_dataspace = DataSpaceId::new(3);
    let test_dataspace_alias = "dataspace3";
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let first_tx = accepted_tx_in_dataspace_by_someone(test_dataspace_alias, &time_source);
    let lane_capacity = Queue::compute_teu_weight(&first_tx);
    assert!(lane_capacity > 0, "expected positive TEU weight");
    let TelemetryTeuFixture {
        metrics,
        state,
        queue,
    } = telemetry_teu_fixture(
        test_lane,
        test_dataspace,
        "lane11",
        test_dataspace_alias,
        lane_capacity,
        &time_source,
    );

    let first_hash = first_tx.as_ref().hash();
    queue
        .push(first_tx, state.view())
        .expect("first push should succeed");
    let second_tx = accepted_tx_in_dataspace_by_someone(test_dataspace_alias, &time_source);
    let second_hash = second_tx.as_ref().hash();
    queue
        .push(second_tx, state.view())
        .expect("second push should succeed");

    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2usize));
    assert_eq!(guards.len(), 2);

    let deferred = queue.enforce_lane_teu_limits(&mut guards);
    assert_eq!(guards.len(), 1);
    assert_eq!(deferred.len(), 1);
    assert_eq!(guards[0].as_ref().hash(), first_hash);
    assert_eq!(deferred[0].as_ref().hash(), second_hash);

    let lane_label = test_lane.as_u32().to_string();
    let recorded = metrics
        .nexus_scheduler_lane_teu_deferral_total
        .with_label_values(&[lane_label.as_str(), "cap_exceeded"])
        .get();
    assert_eq!(recorded, lane_capacity);

    let lane_snapshots = metrics
        .nexus_scheduler_lane_teu_status
        .read()
        .expect("lane TEU cache poisoned");
    let snapshot = lane_snapshots
        .get(&test_lane.as_u32())
        .expect("lane snapshot missing");
    assert_eq!(snapshot.deferrals.cap_exceeded, lane_capacity);
}

#[cfg(feature = "telemetry")]
#[test]
fn queue_backlog_reports_available_lane_headroom() {
    let test_lane = LaneId::new(13);
    let test_dataspace = DataSpaceId::new(9);
    let test_dataspace_alias = "dataspace9";
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let first_tx = accepted_tx_in_dataspace_by_someone(test_dataspace_alias, &time_source);
    let second_tx = accepted_tx_in_dataspace_by_someone(test_dataspace_alias, &time_source);
    let first_teu = Queue::compute_teu_weight(&first_tx);
    let second_teu = Queue::compute_teu_weight(&second_tx);
    let lane_capacity = first_teu.saturating_mul(10);
    assert!(
        lane_capacity > first_teu,
        "expected lane capacity to exceed TEU"
    );
    let TelemetryTeuFixture {
        metrics,
        state,
        queue,
    } = telemetry_teu_fixture(
        test_lane,
        test_dataspace,
        "lane13",
        test_dataspace_alias,
        lane_capacity,
        &time_source,
    );

    queue
        .push(first_tx, state.view())
        .expect("first push should succeed");
    queue
        .push(second_tx, state.view())
        .expect("second push should succeed");

    let pending_teu = first_teu.saturating_add(second_teu);
    let expected_committed = pending_teu.min(lane_capacity);
    let expected_headroom = lane_capacity.saturating_sub(expected_committed);

    let lane_label = test_lane.as_u32().to_string();
    let headroom_events = metrics
        .nexus_scheduler_lane_headroom_events_total
        .with_label_values(&[lane_label.as_str()])
        .get();
    assert_eq!(
        headroom_events, 0,
        "backlog snapshots should not emit warnings"
    );

    let lane_snapshots = metrics
        .nexus_scheduler_lane_teu_status
        .read()
        .expect("lane TEU cache poisoned");
    let snapshot = lane_snapshots
        .get(&test_lane.as_u32())
        .expect("lane snapshot missing");
    assert_eq!(snapshot.committed, expected_committed);
    assert_eq!(snapshot.buckets.headroom, expected_headroom);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn push_records_teu_using_router_assignment() {
    struct StaticRouter {
        lane: LaneId,
        dataspace: DataSpaceId,
    }

    impl LaneRouter for StaticRouter {
        fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
            RoutingDecision::new(self.lane, self.dataspace)
        }
    }

    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let test_lane = LaneId::new(7);
    let test_dataspace = DataSpaceId::new(42);
    install_test_nexus_routes(&mut state, &[(test_lane, test_dataspace)]);
    {
        let mut nexus = state.nexus.write();
        nexus.routing_policy.default_lane = test_lane;
        nexus.routing_policy.default_dataspace = test_dataspace;
    }
    let state = Arc::new(state);
    let router = static_router(test_lane, test_dataspace);
    let queue = Arc::new(Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router,
        &[(test_lane, test_dataspace)],
    ));

    let (account_id, key_pair) = gen_account_in("wonderland");
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let domain_name = unique_test_domain_name("tagged");
    let unregister =
        Unregister::domain(DomainId::try_new(&domain_name, "test-dataspace-42").unwrap());
    let tx = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        account_id,
        &time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([unregister])
    .sign(key_pair.private_key());
    let tx_limits = queue_test_transaction_limits();
    let crypto_cfg = iroha_config::parameters::actual::Crypto::default();
    let tx = AcceptedTransaction::accept(
        tx,
        &chain_id,
        Duration::from_secs(60),
        tx_limits,
        &crypto_cfg,
    )
    .expect("Failed to accept transaction.");
    let hash = tx.as_ref().hash();
    queue
        .push(tx, state.view())
        .expect("Failed to push tx into queue");

    let teu_info = queue
        .tx_teu
        .get(&hash)
        .expect("TEU info missing for routed transaction");
    assert_eq!(teu_info.lane_id, test_lane);
    assert_eq!(teu_info.dataspace_id, test_dataspace);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn push_records_teu_from_ivm_metadata() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let (account_id, key_pair) = gen_account_in("wonderland");
    let max_cycles = 42_000_u64;
    let tx = accepted_ivm_tx_by(account_id, &key_pair, &time_source, max_cycles);
    let hash = tx.as_ref().hash();

    queue
        .push(tx, state.view())
        .expect("Failed to enqueue IVM transaction");

    let info = queue
        .tx_teu
        .get(&hash)
        .expect("TEU info missing for IVM transaction");
    assert_eq!(info.teu, max_cycles);
}

#[tokio::test]
async fn block_events_carry_lane_metadata_from_queue() {
    struct TaggedRouter {
        lane: LaneId,
        dataspace: DataSpaceId,
    }

    impl LaneRouter for TaggedRouter {
        fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
            RoutingDecision::new(self.lane, self.dataspace)
        }
    }

    let expected_lane = LaneId::new(5);
    let expected_dataspace = DataSpaceId::new(13);
    let mut state = test_state();
    install_test_nexus_routes(&mut state, &[(expected_lane, expected_dataspace)]);
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Arc::new(Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        Arc::new(TaggedRouter {
            lane: expected_lane,
            dataspace: expected_dataspace,
        }),
        &[(expected_lane, expected_dataspace)],
    ));

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let routing = queue
        .push_with_lane(tx, state.view())
        .expect("Failed to enqueue transaction");
    assert_eq!(routing.lane_id, expected_lane);
    assert_eq!(routing.dataspace_id, expected_dataspace);
    assert!(
        queue.routing_decisions.contains_key(&hash),
        "routing decision missing from queue cache"
    );

    let state_view = state.view();
    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state_view, nonzero!(1_usize), &mut guards);
    drop(state_view);

    assert_eq!(guards.len(), 1);
    let cached = queue
        .routing_decisions
        .get(&hash)
        .map(|entry| *entry.value())
        .expect("routing cached");
    assert_eq!(cached.lane_id, expected_lane);
    assert_eq!(cached.dataspace_id, expected_dataspace);
    let transactions: Vec<_> = guards
        .iter()
        .map(TransactionGuard::clone_accepted)
        .collect();
    let ledger_entry =
        crate::queue::routing_ledger::take(&hash).expect("routing entry missing from ledger");
    assert_eq!(ledger_entry.lane_id, expected_lane);
    assert_eq!(ledger_entry.dataspace_id, expected_dataspace);
    crate::queue::routing_ledger::record(hash, ledger_entry);

    let new_block = BlockBuilder::new(transactions)
        .chain(0, None)
        .sign(ALICE_KEYPAIR.private_key())
        .unpack(|_| {});
    let header = new_block.header();
    let signed_block: SignedBlock = new_block.into();
    let mut state_block = state.block(header);
    let valid_block = ValidBlock::validate_unchecked(signed_block, &mut state_block).unpack(|_| {});

    drop(guards);

    let ledger_before_event = crate::queue::routing_ledger::take(&hash)
        .expect("routing entry removed before event emission");
    assert_eq!(ledger_before_event.lane_id, expected_lane);
    assert_eq!(ledger_before_event.dataspace_id, expected_dataspace);
    crate::queue::routing_ledger::record(hash, ledger_before_event);

    let tx_event = valid_block
        .produce_events()
        .find_map(|event| match event {
            PipelineEventBox::Transaction(event) if event.hash() == &hash => Some(event),
            _ => None,
        })
        .expect("missing transaction event for routed transaction");

    assert_eq!(tx_event.lane_id(), expected_lane);
    assert_eq!(tx_event.dataspace_id(), expected_dataspace);
}

#[test]
fn proposal_pop_ignores_router_policy_drift_for_admitted_work() {
    let refreshed = RoutingDecision::new(LaneId::new(3), DataSpaceId::new(10));
    let mut state = test_state();
    install_test_nexus_routes(
        &mut state,
        &[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (refreshed.lane_id, refreshed.dataspace_id),
        ],
    );
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router = Arc::new(MutableRouter::new(RoutingDecision::default()));
    let queue = Arc::new(Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router.clone(),
        &[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (refreshed.lane_id, refreshed.dataspace_id),
        ],
    ));

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(RoutingDecision::default())
    );

    router.set(refreshed);
    let state_view = state.view();
    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state_view, &mut expired)
        .expect("proposal pop should return admitted tx");
    drop(state_view);

    assert!(expired.is_empty());
    assert_eq!(guard.routing(), RoutingDecision::default());
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(RoutingDecision::default())
    );
    assert_eq!(
        crate::queue::routing_ledger::get(&hash),
        Some(RoutingDecision::default())
    );

    let transactions = vec![guard.clone_accepted()];
    let new_block = BlockBuilder::new(transactions)
        .chain(0, None)
        .sign(ALICE_KEYPAIR.private_key())
        .unpack(|_| {});
    let header = new_block.header();
    let signed_block: SignedBlock = new_block.into();
    let mut state_block = state.block(header);
    let valid_block = ValidBlock::validate_unchecked(signed_block, &mut state_block).unpack(|_| {});

    drop(guard);
    assert_eq!(
        crate::queue::routing_ledger::get(&hash),
        Some(RoutingDecision::default())
    );

    let tx_event = valid_block
        .produce_events()
        .find_map(|event| match event {
            PipelineEventBox::Transaction(event) if event.hash() == &hash => Some(event),
            _ => None,
        })
        .expect("missing transaction event for admitted routed transaction");

    assert_eq!(tx_event.lane_id(), LaneId::SINGLE);
    assert_eq!(tx_event.dataspace_id(), DataSpaceId::UNIVERSAL);
    let _ = crate::queue::routing_ledger::take(&hash);
}

#[test]
fn proposal_pop_ignores_replacement_router_failure_for_admitted_work() {
    let mut state = test_state();
    install_test_nexus_routes(&mut state, &[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router = Arc::new(MutableRouter::new(RoutingDecision::default()));
    let mut queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router.clone(),
        &[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)],
    );
    let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(8);
    queue.events_sender = event_sender;
    let queue = Arc::new(queue);

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    router.set_error(RoutingResolveError::UnknownLane {
        lane_id: LaneId::new(99),
    });

    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);

    assert_eq!(guards.len(), 1);
    assert_eq!(queue.queued_len(), 0);
    assert_eq!(queue.active_len(), 1);
    assert_eq!(guards[0].routing(), RoutingDecision::default());
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(RoutingDecision::default())
    );
    assert_eq!(
        crate::queue::routing_ledger::get(&hash),
        Some(RoutingDecision::default())
    );
    assert!(!queue.accepted_work_validation_faulted());

    let mut saw_rejected = false;
    while let Ok(event) = event_receiver.try_recv() {
        let EventBox::Pipeline(PipelineEventBox::Transaction(event)) = event else {
            continue;
        };
        if event.hash != hash {
            continue;
        }
        let TransactionStatus::Rejected(_) = &event.status else {
            continue;
        };
        saw_rejected = true;
        break;
    }
    assert!(
        !saw_rejected,
        "replacement-router failure must not reject already accepted work"
    );
}

#[test]
fn proposal_fee_drift_restores_fifo_and_retains_accepted_work() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let (authority, keypair) = gen_account_in("queue_fee_drift");
    let domain_id = DomainId::try_new("queue_fee_drift", "universal").expect("fee drift domain");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let fee_asset = AssetDefinitionId::new(domain_id, "xor".parse().expect("fee drift asset name"));
    let definition = AssetDefinition::numeric(fee_asset.clone())
        .with_name("queue fee drift XOR".to_owned())
        .build(&authority);
    let payer_asset_id = AssetId::new(fee_asset.clone(), authority.clone());
    let payer_asset = Asset::new(payer_asset_id.clone(), Quantity::from(10_u32));
    let world = World::with_assets([domain], [account], [definition], [payer_asset], []);
    let mut state = State::new(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.fees.settlement_mode =
            iroha_config::parameters::actual::NexusFeeSettlementMode::Direct;
        nexus.fees.fee_asset_id = fee_asset.canonical_address();
        nexus.fees.base_fee = Quantity::from(1_u32);
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_instruction_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::zero();
    }

    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let fee_payment = iroha_data_model::transaction::FeePaymentIntent::authority(
        vec![iroha_data_model::transaction::FeeChargeLimit::new(
            iroha_data_model::transaction::FeeChargeKind::Nexus,
            fee_asset,
            Quantity::from(1_u32),
        )],
        None,
    );
    let signed = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        authority,
        &time_source,
        fee_payment,
    )
    .with_instructions([InstructionBox::from(Log::new(
        Level::INFO,
        "fee drift".into(),
    ))])
    .sign(keypair.private_key());
    let tx_limits = queue_test_transaction_limits();
    let tx = AcceptedTransaction::accept_with_time_source(
        signed,
        &chain_id,
        Duration::from_millis(10),
        tx_limits,
        &iroha_config::parameters::actual::Crypto::default(),
        &time_source,
    )
    .expect("accept fee drift transaction");
    let hash = tx.hash();
    let queue = Arc::new(Queue::test(config_factory(), &time_source));
    queue
        .push(tx, state.view())
        .expect("initial funded fee admission should succeed");

    let mut assets = state.world.assets.block();
    assets
        .remove(payer_asset_id)
        .expect("remove payer balance to force fee revalidation drift");
    assets.commit();
    let mut guards = Vec::new();
    queue.get_transactions_for_block_with_state(&state, nonzero!(1_usize), &mut guards);

    assert!(guards.is_empty());
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(queue.fifo_snapshot_locked(), vec![hash]);
    assert!(queue.txs.contains_key(&hash));
    assert!(queue.routing_plans.contains_key(&hash));
    assert!(queue.accepted_work_validation_faulted());
}

#[test]
fn expired_event_prefers_full_plan_over_divergent_legacy_route() {
    let expected = RoutingDecision::new(LaneId::new(5), DataSpaceId::new(13));
    let stale = RoutingDecision::default();
    let mut state = test_state();
    install_test_nexus_routes(&mut state, &[(expected.lane_id, expected.dataspace_id)]);
    let state = Arc::new(state);
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut queue = Queue::test_with_router_for_routes(
        Config {
            transaction_time_to_live: Duration::from_millis(10),
            ..config_factory()
        },
        &time_source,
        Arc::new(MutableRouter::new(expected)),
        &[(expected.lane_id, expected.dataspace_id)],
    );
    let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(8);
    queue.events_sender = event_sender;
    let queue = Arc::new(queue);

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    while event_receiver.try_recv().is_ok() {}

    seed_divergent_route_indexes(&queue, hash, stale, expected);

    time_handle.advance(Duration::from_millis(11));
    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);

    assert!(guards.is_empty());
    assert_eq!(queue.active_len(), 0);
    assert_eq!(crate::queue::routing_ledger::get_plan(&hash), None);
    assert_eq!(crate::queue::routing_ledger::get(&hash), None);

    let mut saw_expired = false;
    while let Ok(event) = event_receiver.try_recv() {
        let EventBox::Pipeline(PipelineEventBox::Transaction(event)) = event else {
            continue;
        };
        if event.hash != hash {
            continue;
        }
        if !matches!(event.status, TransactionStatus::Expired) {
            continue;
        }
        assert_eq!(event.lane_id, expected.lane_id);
        assert_eq!(event.dataspace_id, expected.dataspace_id);
        saw_expired = true;
        break;
    }
    assert!(
        saw_expired,
        "expected expired event to carry full-plan route"
    );
}

#[test]
fn corrupt_route_indexes_retain_accepted_work_without_rejection() {
    let expected = RoutingDecision::new(LaneId::new(5), DataSpaceId::new(13));
    let stale = RoutingDecision::default();
    let mut state = test_state();
    install_test_nexus_routes(&mut state, &[(expected.lane_id, expected.dataspace_id)]);
    let state = Arc::new(state);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router = Arc::new(MutableRouter::new(expected));
    let mut queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router.clone(),
        &[(expected.lane_id, expected.dataspace_id)],
    );
    let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(8);
    queue.events_sender = event_sender;
    let queue = Arc::new(queue);

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    while event_receiver.try_recv().is_ok() {}

    seed_divergent_route_indexes(&queue, hash, stale, expected);
    router.set_error(RoutingResolveError::UnknownLane {
        lane_id: LaneId::new(99),
    });

    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);

    assert!(guards.is_empty());
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(
        crate::queue::routing_ledger::get_plan(&hash),
        Some(RoutingPlan::single(expected))
    );
    assert_eq!(crate::queue::routing_ledger::get(&hash), Some(stale));
    assert!(queue.accepted_work_validation_faulted());

    let mut saw_rejected = false;
    while let Ok(event) = event_receiver.try_recv() {
        let EventBox::Pipeline(PipelineEventBox::Transaction(event)) = event else {
            continue;
        };
        if event.hash != hash {
            continue;
        }
        let TransactionStatus::Rejected(_) = &event.status else {
            continue;
        };
        saw_rejected = true;
        break;
    }
    assert!(
        !saw_rejected,
        "accepted work with corrupt routing indexes must not be rejected or tombstoned"
    );
}

#[tokio::test]
async fn dropping_transaction_guard_clears_removed_hashes() {
    let state = shared_test_state();

    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("Failed to push tx into queue");

    let mut expired_transactions = Vec::new();
    let state_view = state.view();
    let guard = queue
        .pop_from_queue(&state_view, &mut expired_transactions)
        .expect("Expected a transaction guard");
    assert!(expired_transactions.is_empty());

    drop(guard);

    assert!(queue.removed_hashes.is_empty());
}

#[tokio::test]
async fn committing_popped_transaction_does_not_create_fifo_tombstone() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let transaction = accepted_tx_by_someone(&time_source);
    let hash = transaction.as_ref().hash();

    queue
        .push(transaction, state.view())
        .expect("push transaction");
    let mut expired_transactions = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired_transactions)
        .expect("pop transaction");
    assert!(expired_transactions.is_empty());
    assert!(
        !queue.queued_tx_enqueued_at_ms.contains_key(&hash),
        "popping removes the transaction's FIFO owner"
    );

    assert_eq!(queue.remove_committed_hashes([hash], None), 1);
    assert!(
        queue.removed_hashes.is_empty(),
        "an in-flight guard has no stale FIFO hash that needs a tombstone"
    );
    drop(guard);
    assert!(queue.removed_hashes.is_empty());
}

#[tokio::test]
async fn push_tx_overflow() {
    let capacity = nonzero!(10_usize);

    let state = shared_test_state();

    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(100),
            capacity,
            ..Config::default()
        },
        &time_source,
    );

    for _ in 0..capacity.get() {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("Failed to push tx into queue");
        time_handle.advance(Duration::from_millis(10));
    }

    assert!(matches!(
        queue.push(accepted_tx_by_someone(&time_source), state.view()),
        Err(Failure {
            err: Error::Full,
            ..
        })
    ));
}
