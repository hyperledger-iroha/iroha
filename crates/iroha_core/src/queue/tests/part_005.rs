#[test]
fn queue_plan_journal_replay_rejects_aggregate_per_user_overflow_without_prefix() {
    let (_dir, journal_path) = temp_plan_journal("queue-plan-aggregate-per-user.norito");
    let (authority, keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut state = State::new(
        World::with([domain], [account], []),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for aggregate replay test",
    );
    install_single_validator_topology_for_queue_test(&state, 0x95);
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let mut source_config = config_factory();
    source_config.capacity = nonzero!(4_usize);
    source_config.capacity_per_user = nonzero!(2_usize);
    let queue =
        Queue::test_with_router_for_routes(source_config, &time_source, Arc::clone(&router), &[]);
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install aggregate replay journal",
    );
    let plan = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    let admission_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture aggregate replay context");
    let first = accepted_tx_by(authority.clone(), &keypair, &time_source);
    time_handle.advance(Duration::from_millis(1));
    let second = accepted_tx_by(authority.clone(), &keypair, &time_source);
    let hashes = [first.hash(), second.hash()];
    assert_ne!(hashes[0], hashes[1]);
    for transaction in [&first, &second] {
        persist_plan_journal_record(
            &queue,
            transaction,
            &plan,
            &admission_context,
            &time_source,
            "persist aggregate replay owner",
        );
    }
    drop(queue);

    let mut replay_config = source_config;
    replay_config.capacity_per_user = nonzero!(1_usize);
    let replay_queue = Queue::test_with_router_for_routes(replay_config, &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen aggregate replay journal"
        ),
        2
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("aggregate per-user overflow must reject the complete replay");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("per-user capacity"));
    assert_eq!(replay_queue.active_len(), 0);
    assert_eq!(replay_queue.queued_tx_count_for_user(&authority), 0);
    assert!(
        hashes
            .iter()
            .all(|hash| !replay_queue.txs.contains_key(hash))
    );
    assert!(replay_queue.durable_plan_claims.is_empty());
    assert!(replay_queue.tx_hashes.is_empty());
    assert!(replay_queue.tx_gossip.is_empty());
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "installed aggregate replay journal",
            "count retained aggregate replay records"
        ),
        2
    );
}

#[test]
fn queue_plan_journal_replay_rejects_orphaned_startup_fifo_identity() {
    let (_dir, journal_path) = temp_plan_journal("queue-plan-orphaned-fifo.norito");
    let state = lane_reservation_test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install empty orphan-FIFO plan journal",
    );
    let orphan = accepted_tx_by_someone(&time_source).hash();
    let fifo_order = LaneQueueFifoOrderV5::new(1).expect("valid orphan FIFO identity");
    queue.fifo_order_by_hash.insert(orphan, fifo_order);

    let error = queue
        .replay_plan_journal(&state)
        .expect_err("an unowned startup FIFO identity must fail closed");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        error.to_string().contains("orphaned FIFO identity"),
        "unexpected replay error: {error}"
    );
    assert_eq!(
        queue
            .fifo_order_by_hash
            .get(&orphan)
            .map(|entry| *entry.value()),
        Some(fifo_order),
        "failed replay must not rewrite pre-existing FIFO evidence"
    );
    assert_eq!(queue.active_len(), 0);
    assert!(queue.txs.is_empty());
    assert!(queue.tx_hashes.is_empty());
}

#[test]
fn queue_plan_journal_replay_retains_entrypoint_that_fails_stateless_revalidation() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_stateless_rejection.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    install_single_validator_topology_for_queue_test(&state, 0xBE);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_521));
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        Arc::clone(&router),
        &[],
    );
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install stateless-rejection journal",
    );
    let (authority, keypair) = gen_account_in("wonderland");
    let wrong_chain = ChainId::from("wrong-chain-for-queue-journal-replay");
    let signed = TransactionBuilder::new_with_time_source(
        wrong_chain,
        authority,
        &time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(vec![InstructionBox::from(Log::new(
        Level::INFO,
        "wrong-chain journal fixture".into(),
    ))])
    .sign(keypair.private_key());
    let unchecked = AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(signed));
    let hash = unchecked.hash();
    let plan = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    let context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture stateless-rejection context");
    persist_plan_journal_record(
        &queue,
        &unchecked,
        &plan,
        &context,
        &time_source,
        "persist wrong-chain journal fixture",
    );
    let original_len = fs::metadata(&journal_path)
        .expect("stateless-rejection journal metadata")
        .len();
    drop(queue);

    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    open_plan_journal(
        &replay_queue,
        &journal_path,
        true,
        "reopen stateless-rejection journal",
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("wrong-chain journal entrypoint must fail startup");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("failed canonical stateless validation"),
        "unexpected stateless replay error: {error}"
    );
    assert!(!replay_queue.txs.contains_key(&hash));
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "installed stateless-rejection journal",
            "count retained stateless-rejection record"
        ),
        1
    );
    assert_eq!(
        fs::metadata(&journal_path)
            .expect("stateless-rejection journal after failed replay")
            .len(),
        original_len,
        "stateless failure must not append a tombstone or replacement"
    );
}

#[test]
fn queue_plan_journal_retains_unverifiable_plan_and_fails_startup() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let lane = LaneId::new(2);
    let dataspace = DataSpaceId::new(20);
    let router: Arc<dyn LaneRouter> = static_router(lane, dataspace);
    let queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router,
        &[(LaneId::SINGLE, DataSpaceId::UNIVERSAL), (lane, dataspace)],
    );
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();
    let plan = RoutingPlan::single(RoutingDecision::new(lane, dataspace));
    let admission_context = synthetic_queue_plan_admission_context(&plan);
    persist_plan_journal_record(
        &queue,
        &tx,
        &plan,
        &admission_context,
        &time_source,
        "persist replay fixture",
    );
    drop(queue);

    let replay_router: Arc<dyn LaneRouter> = static_router(lane, dataspace);
    let replay_queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        replay_router,
        &[(LaneId::SINGLE, DataSpaceId::UNIVERSAL), (lane, dataspace)],
    );
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("unverifiable acknowledged routing must fail startup");

    assert_verbose_retained_plan_journal_record(
        &replay_queue,
        hash,
        &error,
        "count retained live record",
        Some("unverifiable recovery must never tombstone acknowledged ownership"),
    );
    drop(replay_queue);

    let final_router: Arc<dyn LaneRouter> = static_router(lane, dataspace);
    let final_queue = Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        final_router,
        &[(LaneId::SINGLE, DataSpaceId::UNIVERSAL), (lane, dataspace)],
    );
    assert_eq!(
        open_plan_journal(
            &final_queue,
            &journal_path,
            true,
            "install retained journal"
        ),
        1
    );
}

#[test]
fn queue_plan_journal_retains_admitted_plan_when_current_policy_route_lacks_authority() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let NexusRoutingFixture {
        mut state,
        authority_id,
        authority_keypair,
        ..
    } = nexus_routing_fixture();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let old_route = RoutingDecision::new(LaneId::new(3), DataSpaceId::UNIVERSAL);
    let current_route = RoutingDecision::new(LaneId::new(4), DataSpaceId::UNIVERSAL);
    let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (old_route.lane_id, old_route.dataspace_id),
        (current_route.lane_id, current_route.dataspace_id),
    ]);
    let matcher = LaneRoutingMatcher {
        account: None,
        instruction: Some("unregister::domain".to_string()),
        description: None,
    };

    let mut current_nexus = state.nexus_snapshot();
    current_nexus.enabled = true;
    current_nexus.lane_catalog = (*lane_catalog).clone();
    current_nexus.dataspace_catalog = (*dataspace_catalog).clone();
    current_nexus.fees.base_fee = Quantity::zero();
    current_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane: current_route.lane_id,
        dataspace: Some(current_route.dataspace_id),
        matcher: matcher.clone(),
    }];
    state
        .set_nexus(current_nexus.clone())
        .expect("apply current Nexus state");

    let mut stale_nexus = current_nexus.clone();
    stale_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane: old_route.lane_id,
        dataspace: Some(old_route.dataspace_id),
        matcher,
    }];

    let queue = Queue::test(config_factory(), &time_source);
    queue.reconfigure_nexus_with_state(&stale_nexus, &state, None);
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let tx = accepted_tx_by(authority_id, &authority_keypair, &time_source);
    let hash = tx.hash();
    let stale_plan = queue
        .router
        .read()
        .try_route_plan_with_state(&tx, &state)
        .and_then(|plan| {
            resolve_routing_plan_against_catalogs(
                plan,
                &stale_nexus.lane_catalog,
                &stale_nexus.dataspace_catalog,
            )
        })
        .expect("stale plan resolves against stale Nexus catalogs");
    assert_eq!(stale_plan.coordinator_route(), old_route);
    let admission_context = synthetic_queue_plan_admission_context(&stale_plan);
    persist_plan_journal_record(
        &queue,
        &tx,
        &stale_plan,
        &admission_context,
        &time_source,
        "persist stale-plan fixture",
    );
    drop(queue);

    let replay_queue = Queue::test(config_factory(), &time_source);
    replay_queue.reconfigure_nexus_with_state(&stale_nexus, &state, None);
    assert_eq!(
        replay_queue.routing_policy.read().rules[0].lane,
        old_route.lane_id,
        "restart fixture should begin with stale queue-local Nexus policy"
    );
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("missing current route authority must fail startup");

    assert_verbose_retained_plan_journal_record(
        &replay_queue,
        hash,
        &error,
        "count retained policy record",
        None,
    );
    drop(replay_queue);

    assert_default_plan_journal_retained(&journal_path, &time_source);
}

#[test]
fn queue_plan_journal_retains_dataspace_rebind_without_current_authority() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let lane = LaneId::new(3);
    let old_dataspace = DataSpaceId::new(7);
    let current_dataspace = DataSpaceId::new(8);
    let stale_lane_catalog = LaneCatalog::new(
        nonzero!(4_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: lane,
                dataspace_id: old_dataspace,
                alias: "shared-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("stale lane catalog");
    let current_lane_catalog = LaneCatalog::new(
        nonzero!(4_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: lane,
                dataspace_id: current_dataspace,
                alias: "shared-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("current lane catalog");
    let stale_dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: old_dataspace,
            alias: "old-dataspace".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("stale dataspace catalog");
    let current_dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: current_dataspace,
            alias: "current-dataspace".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("current dataspace catalog");
    let matcher = LaneRoutingMatcher {
        account: None,
        instruction: Some("unregister::account".to_owned()),
        description: None,
    };

    let mut current_nexus = state.nexus_snapshot();
    current_nexus.enabled = true;
    current_nexus.lane_catalog = current_lane_catalog.clone();
    current_nexus.dataspace_catalog = current_dataspace_catalog.clone();
    current_nexus.fees.base_fee = Quantity::zero();
    current_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane,
        dataspace: Some(current_dataspace),
        matcher: matcher.clone(),
    }];
    state
        .set_nexus(current_nexus.clone())
        .expect("apply current Nexus dataspace rebind state");

    let mut stale_nexus = current_nexus;
    stale_nexus.lane_catalog = stale_lane_catalog.clone();
    stale_nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&stale_lane_catalog);
    stale_nexus.dataspace_catalog = stale_dataspace_catalog.clone();
    stale_nexus.routing_policy.rules = vec![LaneRoutingRule {
        lane,
        dataspace: Some(old_dataspace),
        matcher,
    }];

    let queue = Queue::test(config_factory(), &time_source);
    queue.reconfigure_nexus_with_state(&stale_nexus, &state, None);
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let tx = accepted_tx_with(
        authority_id.clone(),
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(Unregister::account(authority_id))],
        Metadata::default(),
    );
    let hash = tx.hash();
    let stale_plan = queue
        .router
        .read()
        .try_route_plan_with_state(&tx, &state)
        .and_then(|plan| {
            resolve_routing_plan_against_catalogs(
                plan,
                &stale_nexus.lane_catalog,
                &stale_nexus.dataspace_catalog,
            )
        })
        .expect("stale plan resolves against stale Nexus catalogs");
    assert_eq!(
        stale_plan.coordinator_route(),
        RoutingDecision::new(lane, old_dataspace)
    );
    let admission_context = synthetic_queue_plan_admission_context(&stale_plan);
    persist_plan_journal_record(
        &queue,
        &tx,
        &stale_plan,
        &admission_context,
        &time_source,
        "persist stale-dataspace fixture",
    );
    drop(queue);

    let replay_queue = Queue::test(config_factory(), &time_source);
    replay_queue.reconfigure_nexus_with_state(&stale_nexus, &state, None);
    assert_eq!(
        replay_queue
            .dataspace_catalog
            .read()
            .by_id(old_dataspace)
            .map(|entry| entry.alias.as_str()),
        Some("old-dataspace"),
        "restart fixture should begin with stale queue-local dataspace catalog"
    );
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("missing re-bound route authority must fail startup");

    assert_verbose_retained_plan_journal_record(
        &replay_queue,
        hash,
        &error,
        "count retained dataspace-rebind record",
        None,
    );
    drop(replay_queue);

    assert_default_plan_journal_retained(&journal_path, &time_source);
}

#[test]
fn queue_plan_journal_retains_retired_elastic_plan_without_rebinding() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    {
        let elastic_lane = managed_autoscale_lane(LaneId::new(1), "elastic-lane-1", 2);

        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lanes = nonzero!(1_u32);
        nexus.autoscale.max_lanes = nonzero!(8_u32);
        zero_nexus_fees(nexus);
        nexus.lane_catalog =
            LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), elastic_lane])
                .expect("lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }
    seed_committed_height_for_queue_test(&state, 2);

    let queue = Queue::test(config_factory(), &time_source);
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (tx, stale_plan) = (0_u32..512)
        .map(|idx| {
            let tx = accepted_tx_with(
                authority_id.clone(),
                &authority_keypair,
                &time_source,
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    format!("journal corrupt elastic range {idx}").into(),
                ))],
                Metadata::default(),
            );
            let plan = queue
                .route_plan_with_state(&tx, &state)
                .expect("valid autoscale route should resolve");
            (tx, plan)
        })
        .find(|(_, plan)| plan.coordinator_route().lane_id == LaneId::new(1))
        .expect("fixture should find a transaction routed to elastic lane");
    let hash = tx.hash();
    let admission_context = synthetic_queue_plan_admission_context(&stale_plan);
    persist_plan_journal_record(
        &queue,
        &tx,
        &stale_plan,
        &admission_context,
        &time_source,
        "persist stale-elastic-plan fixture",
    );
    drop(queue);

    {
        let nexus = state.nexus.get_mut();
        let mut lanes = nexus.lane_catalog.lanes().to_vec();
        lanes.push(LaneConfig {
            id: LaneId::new(2),
            alias: "manual-lane-inside-elastic-range".to_owned(),
            ..LaneConfig::default()
        });
        nexus.lane_catalog =
            LaneCatalog::new(nonzero!(3_u32), lanes).expect("corrupted lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }

    let replay_queue = Queue::test(config_factory(), &time_source);
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    assert_eq!(
        replay_queue
            .route_plan_with_state(&tx, &state)
            .expect("corrupted elastic range should still resolve to base lane")
            .coordinator_route(),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );

    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("retired elastic ownership must fail startup without rebinding");

    assert!(error.to_string().contains("retaining"));
    assert!(!replay_queue.txs.contains_key(&hash));
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "installed replay journal",
            "count retained elastic record"
        ),
        1
    );
    drop(replay_queue);

    assert_default_plan_journal_retained(&journal_path, &time_source);
}

#[test]
fn queue_plan_journal_retains_inactive_future_autoscale_plan_fail_closed() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let mut state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    install_future_autoscale_lane(&mut state);
    seed_committed_height_for_queue_test(&state, 6);

    let queue = Queue::test(config_factory(), &time_source);
    open_plan_journal(&queue, &journal_path, true, "install journal");
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();
    let forged_plan =
        RoutingPlan::single(RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL));
    let admission_context = synthetic_queue_plan_admission_context(&forged_plan);
    persist_plan_journal_record(
        &queue,
        &tx,
        &forged_plan,
        &admission_context,
        &time_source,
        "persist forged future-lane fixture",
    );
    drop(queue);

    let replay_queue = Queue::test(config_factory(), &time_source);
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    assert_eq!(
        replay_queue
            .route_plan_with_state(&tx, &state)
            .expect("live route should resolve")
            .coordinator_route(),
        RoutingDecision::default(),
        "live routing must not select the future-created elastic lane"
    );

    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("future-lane evidence must fail startup without rebinding");

    assert!(error.to_string().contains("retaining"));
    assert!(!replay_queue.txs.contains_key(&hash));
    assert!(replay_queue.routing_decisions.get(&hash).is_none());
    assert!(replay_queue.routing_plans.get(&hash).is_none());
    assert_eq!(
        routing_ledger::get_plan(&hash),
        None,
        "retained future-created plan must not enter the local routing ledger"
    );
    drop(replay_queue);

    assert_default_plan_journal_retained(&journal_path, &time_source);
}

#[test]
fn queue_plan_journal_retains_inactive_native_amx_participant_without_rebinding() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let NativeAmxParticipantDriftFixture {
        state,
        tx,
        stale_plan,
        current_plan,
    } = native_amx_participant_drift_fixture(&time_source, false);
    let hash = tx.hash();
    assert_eq!(
        stale_plan.coordinator_route(),
        current_plan.coordinator_route()
    );
    assert_ne!(stale_plan.digest(), current_plan.digest());

    let queue = Queue::test(config_factory(), &time_source);
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let admission_context = synthetic_queue_plan_admission_context(&stale_plan);
    persist_plan_journal_record(
        &queue,
        &tx,
        &stale_plan,
        &admission_context,
        &time_source,
        "persist stale Native participant fixture",
    );
    drop(queue);

    let replay_queue = Queue::test(config_factory(), &time_source);
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    assert_eq!(
        replay_queue
            .route_plan_with_state(&tx, &state)
            .expect("current Native AMX plan should resolve"),
        current_plan
    );

    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("incomplete Native AMX authority must fail startup");

    assert!(error.to_string().contains("retaining"));
    assert!(!replay_queue.txs.contains_key(&hash));
    drop(replay_queue);

    assert_default_plan_journal_retained(&journal_path, &time_source);
}

#[test]
fn queue_plan_journal_tombstones_clear_all_records() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let state = test_state();
    install_single_validator_topology_for_queue_test(&state, 0xA8);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router = single_lane_router();
    let queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router.clone(), &[]);
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(tx, &state, plan, None)
        .expect("push with plan");
    assert!(queue.txs.contains_key(&hash));

    queue.clear_all();
    assert!(!queue.txs.contains_key(&hash));
    drop(queue);

    assert_cleared_plan_journal_replays_empty(&journal_path, &time_source, router, &state, hash);
}

#[test]
fn queue_plan_journal_tombstones_clear_all_inflight_records() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let state = shared_test_state();
    install_single_validator_topology_for_queue_test(&state, 0xA9);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router = single_lane_router();
    let queue = Arc::new(Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        router.clone(),
        &[],
    ));
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.hash();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(tx, &state, plan, None)
        .expect("push with plan");

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("in-flight guard");
    assert!(queue.txs.contains_key(&hash));
    assert!(queue.tx_hashes.is_empty());

    queue.clear_all();
    drop(guard);
    drop(queue);

    assert_cleared_plan_journal_replays_empty(&journal_path, &time_source, router, &state, hash);
}

#[test]
fn globally_bound_guard_drop_restores_exact_fifo_with_absent_registry() {
    let fixture = globally_bound_guard_fixture();
    let hash = fixture.transaction.hash();
    let follower_hash = fixture.follower_transaction.hash();
    fixture
        .queue
        .push_with_lane_with_state(fixture.follower_transaction.clone(), &fixture.state)
        .expect("enqueue FIFO follower");
    assert_eq!(
        fixture
            .state
            .queue_plan_admission_binding_registry_match(&fixture.binding)
            .expect("read absent global guard registry"),
        QueuePlanAdmissionRegistryMatch::Absent
    );

    let guard = fixture.pop_guard();
    assert_eq!(fixture.queue.active_len(), 2);
    assert_eq!(fixture.queue.queued_len(), 1);
    drop(guard);

    fixture.assert_restored_fifo_owner_with_order(&[hash, follower_hash]);
}

#[test]
fn globally_bound_guard_drop_restores_exact_fifo_with_exact_registry() {
    let fixture = globally_bound_guard_fixture();
    let hash = fixture.transaction.hash();
    let follower_hash = fixture.follower_transaction.hash();
    fixture
        .queue
        .push_with_lane_with_state(fixture.follower_transaction.clone(), &fixture.state)
        .expect("enqueue FIFO follower");
    install_queue_plan_registry_value_for_test(
        &fixture.state,
        &fixture.binding,
        fixture.binding.canonical_hash(),
    );
    assert_eq!(
        fixture
            .state
            .queue_plan_admission_binding_registry_match(&fixture.binding)
            .expect("read exact global guard registry"),
        QueuePlanAdmissionRegistryMatch::Exact
    );

    let guard = fixture.pop_guard();
    drop(guard);

    fixture.assert_restored_fifo_owner_with_order(&[hash, follower_hash]);
}

#[test]
fn globally_bound_guard_drop_preserves_claim_for_later_conflict_rejection() {
    let fixture = globally_bound_guard_fixture();
    let hash = fixture.transaction.hash();

    let guard = fixture.pop_guard();
    drop(guard);
    fixture.assert_restored_fifo_owner();

    install_queue_plan_registry_value_for_test(
        &fixture.state,
        &fixture.binding,
        Hash::new(b"conflicting-global-guard-binding"),
    );
    assert_eq!(
        fixture
            .state
            .queue_plan_admission_binding_registry_match(&fixture.binding)
            .expect("read conflicting global guard registry"),
        QueuePlanAdmissionRegistryMatch::Conflict
    );
    fixture
        .time_handle
        .advance(fixture.transaction_time_to_live + Duration::from_millis(1));

    let mut expired = Vec::new();
    assert!(
        fixture
            .queue
            .pop_from_queue(&fixture.state.view(), &mut expired)
            .is_none(),
        "the conflicting globally admitted owner must be rejected, not selected"
    );
    assert!(expired.is_empty());
    assert!(
        fixture.queue.removed_hashes.contains_key(&hash),
        "exact conflict rejection must leave a stale-FIFO removal marker"
    );
    fixture.assert_terminally_removed();
}

#[test]
fn globally_bound_guard_drop_is_terminally_idempotent_across_remove_and_clear_orderings() {
    let removed_before_drop = globally_bound_guard_fixture();
    let hash = removed_before_drop.transaction.hash();
    let guard = removed_before_drop.pop_guard();
    assert_eq!(
        removed_before_drop
            .queue
            .remove_committed_hashes([hash], None),
        1
    );
    drop(guard);
    removed_before_drop.assert_terminally_removed();

    let removed_after_drop = globally_bound_guard_fixture();
    let hash = removed_after_drop.transaction.hash();
    drop(removed_after_drop.pop_guard());
    removed_after_drop.assert_restored_fifo_owner();
    assert_eq!(
        removed_after_drop
            .queue
            .remove_committed_hashes([hash], None),
        1
    );
    removed_after_drop.assert_terminally_removed();

    let cleared_before_drop = globally_bound_guard_fixture();
    let guard = cleared_before_drop.pop_guard();
    cleared_before_drop.queue.clear_all();
    drop(guard);
    cleared_before_drop.assert_terminally_removed();

    let cleared_after_drop = globally_bound_guard_fixture();
    drop(cleared_after_drop.pop_guard());
    cleared_after_drop.assert_restored_fifo_owner();
    cleared_after_drop.queue.clear_all();
    cleared_after_drop.assert_terminally_removed();
}

#[test]
fn globally_bound_guard_drop_restores_during_unwind() {
    let fixture = globally_bound_guard_fixture();
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = fixture.pop_guard();
        panic!("exercise globally bound guard unwind");
    }));
    assert!(unwind.is_err());

    fixture.assert_restored_fifo_owner();
}

#[test]
fn globally_bound_guard_drop_restore_failure_retains_evidence_and_latches_fault() {
    let fixture = globally_bound_guard_fixture();
    let hash = fixture.transaction.hash();
    let guard = fixture.pop_guard();
    assert!(
        fixture.queue.fifo_order_by_hash.remove(&hash).is_some(),
        "remove exact FIFO identity to force restoration failure"
    );

    drop(guard);

    assert!(fixture.queue.accepted_work_validation_faulted());
    assert_eq!(fixture.queue.active_len(), 1);
    assert_eq!(fixture.queue.queued_len(), 0);
    assert!(fixture.queue.txs.contains_key(&hash));
    assert!(fixture.queue.routing_decisions.contains_key(&hash));
    assert!(fixture.queue.routing_plans.contains_key(&hash));
    assert!(
        fixture
            .queue
            .durable_plan_claims
            .get(&hash)
            .is_some_and(|claim| claim.global_admission_identity.is_some())
    );
    assert_eq!(fixture.queue.inflight_guards.load(Ordering::Relaxed), 0);
    fixture.assert_live_journal_claim();
}

#[test]
fn globally_bound_guard_drop_routing_drift_retains_evidence_and_latches_fault() {
    let fixture = globally_bound_guard_fixture();
    let hash = fixture.transaction.hash();
    let guard = fixture.pop_guard();
    fixture.queue.routing_decisions.insert(
        hash,
        RoutingDecision::new(LaneId::new(77), DataSpaceId::new(88)),
    );

    drop(guard);

    assert!(fixture.queue.accepted_work_validation_faulted());
    assert_eq!(fixture.queue.active_len(), 1);
    assert_eq!(fixture.queue.queued_len(), 0);
    assert!(fixture.queue.txs.contains_key(&hash));
    assert!(fixture.queue.routing_plans.contains_key(&hash));
    assert!(
        fixture
            .queue
            .durable_plan_claims
            .get(&hash)
            .is_some_and(|claim| claim.global_admission_identity.is_some())
    );
    assert_eq!(fixture.queue.inflight_guards.load(Ordering::Relaxed), 0);
    fixture.assert_live_journal_claim();
}

#[test]
fn push_wakes_sumeragi_when_configured() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let (wake_tx, wake_rx) = std::sync::mpsc::sync_channel(1);
    queue.set_sumeragi_wake(wake_tx);

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push should succeed");

    assert!(matches!(wake_rx.try_recv(), Ok(())));
}

#[test]
fn bounded_pending_snapshot_is_fifo_bounded_and_non_destructive() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.hash();
    let second = accepted_tx_by_someone(&time_source);
    let second_hash = second.hash();
    queue.push(first, state.view()).expect("push first");
    queue.push(second, state.view()).expect("push second");

    let (snapshot, _lease) = queue
        .bounded_pending_snapshot(&state.view(), NonZeroUsize::new(1).expect("non-zero bound"))
        .expect("queue selection must remain healthy");
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].hash(), first_hash);
    assert!(queue.contains_transaction_hash(first_hash));
    assert!(queue.contains_transaction_hash(second_hash));
    assert_eq!(queue.active_len(), 2);
}

#[test]
fn durability_transition_defers_reads_without_reordering_fifo_or_latching_fault() {
    let mut state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());

    let first = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &first);
    let first_hash = first.hash();
    let second = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &second);
    let second_hash = second.hash();
    queue.push(first.clone(), state.view()).expect("push first");
    queue.push(second, state.view()).expect("push second");

    let queue_guard = queue.push_remove_lock.lock();
    let transition = queue
        .begin_durability_transition_locked([first_hash])
        .expect("start exact durability transition");
    drop(queue_guard);

    assert!(matches!(
        queue.route_plan_with_state(&first, &state),
        Err(RoutingResolveError::StaleRoutingPlan)
    ));
    assert!(
        !queue.accepted_work_validation_faulted(),
        "temporary rollover unavailability must not become a sticky validation fault"
    );
    assert_eq!(
        queue.pop_queued_hash(),
        None,
        "a later FIFO transaction must not overtake the transitioning head"
    );
    let queue_guard = queue.push_remove_lock.lock();
    assert_eq!(queue.fifo_snapshot_locked(), vec![first_hash, second_hash]);
    drop(queue_guard);

    drop(transition);
    assert_eq!(queue.pop_queued_hash(), Some(first_hash));
    assert_eq!(queue.pop_queued_hash(), Some(second_hash));
}

#[test]
fn nexus_revalidation_skips_owner_removed_after_hash_snapshot_without_latching_fault() {
    let fixture = globally_bound_guard_fixture();
    let queue = Arc::clone(&fixture.queue);
    let binding = fixture.binding.clone();
    let hash = fixture.transaction.hash();
    let reached = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    *queue.nexus_revalidation_snapshot_handoff.lock() = Some(QueueDurabilityObserverLockHandoff {
        reached: Arc::clone(&reached),
        resume: Arc::clone(&resume),
    });

    thread::scope(|scope| {
        let observer_queue = Arc::clone(&queue);
        let state = &fixture.state;
        let observer = scope.spawn(move || {
            let router = observer_queue.router.read().clone();
            let lane_catalog = observer_queue.lane_catalog.read().clone();
            let dataspace_catalog = observer_queue.dataspace_catalog.read().clone();
            observer_queue.revalidate_pending_transactions_with_state(
                &router,
                state,
                &lane_catalog,
                &dataspace_catalog,
                true,
            );
        });

        reached.wait();
        assert!(
            matches!(
                queue.reject_exact_queue_plan_admission_claim(&binding),
                Ok(true)
            ),
            "the terminal owner removal must complete after the reconfiguration hash snapshot"
        );
        assert!(!queue.txs.contains_key(&hash));
        resume.wait();
        observer.join().expect("join Nexus revalidation observer");
    });

    assert!(
        !queue.accepted_work_validation_faulted(),
        "a hash removed after the outer snapshot is completed ownership, not corruption"
    );
    fixture.assert_terminally_removed();
}

#[test]
fn bounded_pending_snapshot_prunes_stale_front_and_excludes_inflight_guard() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.hash();
    let second = accepted_tx_by_someone(&time_source);
    let second_hash = second.hash();
    queue.push(first, state.view()).expect("push first");
    queue.push(second, state.view()).expect("push second");

    let mut expired = Vec::new();
    let inflight = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("oldest transaction becomes in-flight");
    assert_eq!(inflight.as_ref().hash(), first_hash);

    let (snapshot, _lease) = queue
        .bounded_pending_snapshot(&state.view(), NonZeroUsize::new(2).expect("non-zero bound"))
        .expect("queue selection must remain healthy");
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].hash(), second_hash);
    assert!(
        snapshot
            .iter()
            .all(|transaction| transaction.hash() != first_hash)
    );

    drop(inflight);
}
