#[test]
fn reconfigure_nexus_with_state_fails_closed_on_corrupt_native_amx_plan_index() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let CorruptNativeAmxQueueFixture {
        participant: fixture,
        queue,
        hash,
    } = corrupt_native_amx_queue_fixture(&time_source);

    let nexus = fixture.state.nexus_snapshot();
    queue.reconfigure_nexus_with_state(&nexus, &fixture.state, None);

    assert_corrupt_native_amx_plan_retained(&queue, &fixture, hash);
}

#[test]
fn reconfigure_nexus_with_view_fails_closed_on_corrupt_native_amx_plan_index() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let CorruptNativeAmxQueueFixture {
        participant: fixture,
        queue,
        hash,
    } = corrupt_native_amx_queue_fixture(&time_source);

    let nexus = fixture.state.nexus_snapshot();
    let state_view = fixture.state.view();
    queue.reconfigure_nexus(&nexus, &state_view, None);
    drop(state_view);

    assert_corrupt_native_amx_plan_retained(&queue, &fixture, hash);
}

#[test]
fn proposal_pop_restores_fifo_and_fails_closed_on_corrupt_native_amx_plan_index() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut fixture = native_amx_participant_drift_fixture(&time_source, true);
    {
        let nexus = fixture.state.nexus.get_mut();
        zero_nexus_fees(nexus);
    }
    assert_eq!(
        fixture.stale_plan.coordinator_route(),
        fixture.current_plan.coordinator_route()
    );
    assert_ne!(fixture.stale_plan, fixture.current_plan);

    let queue = Arc::new(Queue::test(config_factory(), &time_source));
    let hash = fixture.tx.hash();
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            fixture.tx.clone(),
            &fixture.state,
            fixture.current_plan.clone(),
            None,
        )
        .expect("current Native AMX plan should enqueue");
    let second = accepted_tx_by_someone(&time_source);
    let second_authority = second
        .external()
        .expect("later FIFO transaction should be external")
        .authority()
        .clone();
    register_test_authority(&mut fixture.state, &second_authority);
    let second_hash = second.hash();
    queue
        .push(second, fixture.state.view())
        .expect("enqueue later FIFO transaction");
    queue.routing_plans.insert(hash, fixture.stale_plan.clone());
    queue
        .routing_decisions
        .insert(hash, fixture.stale_plan.coordinator_route());
    crate::queue::routing_ledger::record_plan_bounded(
        hash,
        fixture.stale_plan.clone(),
        queue.capacity.get(),
    );

    let state_view = fixture.state.view();
    let mut expired = Vec::new();
    let guard = queue.pop_from_queue(&state_view, &mut expired);
    drop(state_view);

    assert!(expired.is_empty());
    assert!(guard.is_none());
    assert_eq!(queue.active_len(), 2);
    assert_eq!(queue.queued_len(), 2);
    assert_eq!(
        queue.fifo_snapshot_locked(),
        vec![hash, second_hash],
        "failed selection must restore the original hash ahead of later FIFO ownership"
    );
    assert!(queue.accepted_work_validation_faulted());
    assert_eq!(
        queue
            .routing_plans
            .get(&hash)
            .map(|entry| entry.value().clone()),
        Some(fixture.stale_plan.clone())
    );
    assert_eq!(
        crate::queue::routing_ledger::get_plan(&hash),
        Some(fixture.stale_plan)
    );
    let _ = crate::queue::routing_ledger::take_plan(&hash);
    let _ = crate::queue::routing_ledger::take(&hash);
}

#[test]
fn push_with_gossip_payload_with_state_and_routing_rejects_native_amx_participant_drift() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let fixture = native_amx_participant_drift_fixture(&time_source, true);
    assert_eq!(
        fixture.stale_plan.coordinator_route(),
        fixture.current_plan.coordinator_route()
    );
    assert_ne!(fixture.stale_plan.digest(), fixture.current_plan.digest());

    let queue = Queue::test(config_factory(), &time_source);
    let hash = fixture.tx.hash();
    let payload = fixture.tx.entrypoint_bytes();
    let err = queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            fixture.tx.clone(),
            &fixture.state,
            fixture.stale_plan,
            Some(Arc::clone(&payload)),
        )
        .expect_err("direct admission must reject stale Native AMX participant legs");

    assert_native_amx_drift_rejection(
        &err,
        &queue,
        &fixture.tx,
        &fixture.state,
        &fixture.current_plan,
        hash,
        "unexpected direct admission rejection",
        "rejected direct admission must not publish gossip notifications",
        true,
    );
}

#[test]
fn push_with_gossip_payload_with_state_and_routing_rejects_future_created_autoscale_plan() {
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    install_future_autoscale_lane(&mut state);
    seed_committed_height_for_queue_test(&state, 6);

    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_with(
        authority_id,
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "forged future autoscale plan".into(),
        ))],
        Metadata::default(),
    );
    let hash = tx.hash();
    let forged_plan =
        RoutingPlan::single(RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL));

    assert_eq!(
        queue
            .route_plan_with_state(&tx, &state)
            .expect("live route should resolve")
            .coordinator_route(),
        RoutingDecision::default(),
        "live routing must not select the future-created elastic lane"
    );
    let err = queue
        .push_with_gossip_payload_with_state_and_routing_plan(tx, &state, forged_plan, None)
        .expect_err("forged future-created autoscale plan must reject");

    assert!(
        matches!(
            &err,
            Failure {
                err: Error::UnresolvedRoute { .. },
                ..
            }
        ),
        "unexpected future-created plan rejection: {err:?}"
    );
    if let Error::UnresolvedRoute { reason } = &err.err {
        assert!(
            reason.contains("not active"),
            "future-created plan rejection should explain active-height mismatch: {reason}"
        );
    }
    assert!(!queue.txs.contains_key(&hash));
    assert!(queue.routing_decisions.get(&hash).is_none());
    assert!(queue.routing_plans.get(&hash).is_none());
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    assert_eq!(
        routing_ledger::get_plan(&hash),
        None,
        "rejected future-created plan must not enter the local routing ledger"
    );
    assert!(
        queue.tx_gossip.pop().is_none(),
        "rejected direct admission must not publish gossip notifications"
    );
}

#[test]
fn batch_push_with_precomputed_routing_rejects_native_amx_participant_drift() {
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
        .push_batch_with_lane_with_state_and_routing_plans(
            vec![(fixture.tx.clone(), fixture.stale_plan)],
            &fixture.state,
        )
        .expect_err("batch admission must reject stale Native AMX participant legs");

    assert_native_amx_drift_rejection(
        &err,
        &queue,
        &fixture.tx,
        &fixture.state,
        &fixture.current_plan,
        hash,
        "unexpected batch rejection",
        "rejected batch must not publish gossip notifications",
        false,
    );
}

#[test]
fn batch_push_with_precomputed_routing_enqueues_in_order_without_side_payload_cache() {
    let state = test_state();
    let (time_handle, time_source, queue) = queue_fixture(Duration::default());
    let routing = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);

    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.as_ref().hash();
    let first_payload = first.entrypoint_bytes();
    time_handle.advance(Duration::from_millis(1));
    let second = accepted_tx_by_someone(&time_source);
    let second_hash = second.as_ref().hash();
    let second_payload = second.entrypoint_bytes();

    let accepted = queue
        .push_batch_with_lane_with_state_and_routing_plans(
            vec![
                (first, RoutingPlan::single(routing)),
                (second, RoutingPlan::single(routing)),
            ],
            &state,
        )
        .expect("batch should be accepted");

    assert_eq!(accepted, 2);
    assert_eq!(queue.active_len(), 2);
    assert_eq!(queue.queued_len(), 2);
    assert_eq!(queue.current_backpressure().queued(), 2);

    let batch = queue.gossip_batch_with_state(2, &state);
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].tx.as_ref().hash(), first_hash);
    assert_eq!(batch[0].payload.as_slice(), first_payload.as_slice());
    assert!(Arc::ptr_eq(&batch[0].payload, &first_payload));
    assert_eq!(batch[0].routing, routing);
    assert_eq!(batch[1].tx.as_ref().hash(), second_hash);
    assert_eq!(batch[1].payload.as_slice(), second_payload.as_slice());
    assert!(Arc::ptr_eq(&batch[1].payload, &second_payload));
    assert_eq!(batch[1].routing, routing);
}

#[test]
fn batch_push_duplicate_matches_single_push_prefix_semantics() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let routing = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let result = queue.push_batch_with_lane_with_state_and_routing_plans(
        vec![
            (tx.clone(), RoutingPlan::single(routing)),
            (tx, RoutingPlan::single(routing)),
        ],
        &state,
    );

    assert!(
        matches!(
            result,
            Err(Failure {
                err: Error::IsInQueue,
                ..
            })
        ),
        "unexpected duplicate result: {result:?}"
    );
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(queue.current_backpressure().queued(), 1);
    assert_eq!(
        queue.tx_gossip.pop(),
        Some(hash),
        "accepted prefix should publish one gossip notification"
    );
    assert!(
        queue.tx_gossip.pop().is_none(),
        "duplicate suffix must not publish a notification"
    );
    let batch = queue.gossip_batch_with_state(2, &state);
    assert_eq!(batch.len(), 0);
}

#[test]
fn batch_push_full_queue_preserves_successful_prefix() {
    let state = test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut cfg = config_factory();
    cfg.capacity = nonzero!(1_usize);
    let queue = Queue::test(cfg, &time_source);
    let routing = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);

    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.as_ref().hash();
    time_handle.advance(Duration::from_millis(1));
    let second = accepted_tx_by_someone(&time_source);

    let result = queue.push_batch_with_lane_with_state_and_routing_plans(
        vec![
            (first, RoutingPlan::single(routing)),
            (second, RoutingPlan::single(routing)),
        ],
        &state,
    );

    assert!(
        matches!(
            result,
            Err(Failure {
                err: Error::Full,
                ..
            })
        ),
        "unexpected full-queue result: {result:?}"
    );
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert!(queue.current_backpressure().is_saturated());
    let batch = queue.gossip_batch_with_state(2, &state);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].tx.as_ref().hash(), first_hash);
}

#[test]
fn batch_push_per_user_limit_preserves_successful_prefix() {
    let state = test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut cfg = config_factory();
    cfg.capacity_per_user = nonzero!(1_usize);
    let queue = Queue::test(cfg, &time_source);
    let routing = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    let (account_id, key_pair) = gen_account_in("wonderland");

    let first = accepted_tx_by(account_id.clone(), &key_pair, &time_source);
    let first_hash = first.as_ref().hash();
    time_handle.advance(Duration::from_millis(1));
    let second = accepted_tx_by(account_id.clone(), &key_pair, &time_source);

    let result = queue.push_batch_with_lane_with_state_and_routing_plans(
        vec![
            (first, RoutingPlan::single(routing)),
            (second, RoutingPlan::single(routing)),
        ],
        &state,
    );

    assert!(
        matches!(
            result,
            Err(Failure {
                err: Error::MaximumTransactionsPerUser,
                ..
            })
        ),
        "unexpected per-user result: {result:?}"
    );
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(queue.queued_tx_count_for_user(&account_id), 1);
    assert_eq!(queue.current_backpressure().queued(), 1);
    let batch = queue.gossip_batch_with_state(2, &state);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].tx.as_ref().hash(), first_hash);
}

fn config_factory() -> Config {
    Config {
        transaction_time_to_live: Duration::from_secs(100),
        capacity: 100.try_into().unwrap(),
        ..Config::default()
    }
}

fn install_test_nexus_routes(state: &mut State, routes: &[(LaneId, DataSpaceId)]) {
    let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(routes);
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = (*lane_catalog).clone();
    nexus.configured_lane_catalog = nexus.lane_catalog.clone();
    nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog = (*dataspace_catalog).clone();
    zero_nexus_fees(&mut nexus);
    // Keep the state snapshot aligned with the queue so route activity checks
    // do not replace the explicit test router.
    *state.nexus.write() = nexus;
    state.reseed_static_lane_incarnations_for_tests();
}

fn world_with_uaid_account(
    uaid: UniversalAccountId,
    dataspace: DataSpaceId,
    bind_manifest: bool,
) -> (World, AccountId, KeyPair) {
    let (account_id, key_pair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone())
        .with_uaid(Some(uaid))
        .build(&account_id);

    let mut world = World::with([domain], [account], []);
    if bind_manifest {
        let manifest = AssetPermissionManifest {
            version: ManifestVersion::default(),
            uaid,
            dataspace,
            issued_ms: 1,
            activation_epoch: 1,
            expiry_epoch: None,
            entries: Vec::new(),
        };
        let mut record = SpaceDirectoryManifestRecord::new(manifest);
        record.lifecycle.mark_activated(1);
        let mut set = SpaceDirectoryManifestSet::default();
        set.upsert(record);
        world.space_directory_manifests.insert(uaid, set);
        let mut bindings = UaidDataspaceBindings::default();
        bindings.bind_account(dataspace, account_id.clone());
        world.uaid_dataspaces.insert(uaid, bindings);
    }

    (world, account_id, key_pair)
}

#[tokio::test]
async fn push_tx() {
    let state = shared_test_state();

    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("Failed to push tx into queue");
}
