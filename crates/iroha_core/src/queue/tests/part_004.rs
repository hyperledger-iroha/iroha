#[test]
fn strict_durable_claim_retry_does_not_resurrect_removed_queue_ownership() {
    let (_dir, journal_path) = temp_plan_journal("strict-claim-removed-v4.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    install_single_validator_topology_for_queue_test(&state, 0x9A);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(987));
    let queue = single_lane_routed_queue(&time_source);
    open_plan_journal(&queue, &journal_path, true, "install removed-claim journal");
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve removed-claim route");
    let context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture removed-claim context");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &context,
        )
        .expect("persist claim before ownership removal");
    assert_eq!(queue.remove_committed_hashes([hash], None), 1);
    assert_eq!(queue.active_len(), 0);
    assert_eq!(
        live_plan_journal_record_count(
            &queue,
            "removed-claim journal",
            "count live records after removal"
        ),
        0
    );
    let removed_len = std::fs::metadata(&journal_path)
        .expect("removed-claim journal metadata")
        .len();
    queue.durable_plan_claims.remove(&hash);
    assert!(
        queue.removed_hashes.contains_key(&hash),
        "removed ownership marker must outlive the durable-claim index entry"
    );
    assert!(!queue.has_revalidatable_durable_plan_claim_with_state(&tx, &state, &plan, &context,));

    let removed_retry_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(tx, &state, plan, &context)
        .expect_err("removed queue ownership must not be resurrected by an exact retry");
    assert!(matches!(
        removed_retry_error.err,
        Error::UnresolvedRoute { ref reason } if reason.contains("previously removed")
    ));
    assert_eq!(queue.active_len(), 0);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("removed-claim journal metadata after retry")
            .len(),
        removed_len,
        "removed retry must not append a replacement Put"
    );
}

#[test]
fn v4_replay_rejects_same_lane_id_after_incarnation_recreation() {
    let (_dir, journal_path) = temp_plan_journal("stale-incarnation-v4.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![0x98; 32], iroha_crypto::Algorithm::Ed25519);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(PeerId::new(validator_key.public_key().clone()));
        topology.commit();
    }
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_012));
    let make_queue = || single_lane_routed_queue(&time_source);
    let queue = make_queue();
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install V4 stale-incarnation journal",
    );
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve original incarnation route");
    let original_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture original incarnation context");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &original_context,
        )
        .expect("persist original incarnation claim");
    let original_journal_len = std::fs::metadata(&journal_path)
        .expect("stale-incarnation journal metadata")
        .len();

    {
        // This queue-only ABA test intentionally changes just the authoritative in-memory
        // routing/incarnation state; Kura geometry and marker replacement are out of scope.
        let nexus = state.nexus.get_mut();
        let mut lanes = nexus.lane_catalog.lanes().to_vec();
        lanes[0].alias = "recreated-single-lane".to_owned();
        nexus.lane_catalog =
            LaneCatalog::new(nonzero!(1_u32), lanes).expect("recreated lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }
    state.reseed_static_lane_incarnations();
    let current_context = make_queue()
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture recreated incarnation context");
    assert_ne!(
        current_context.route_incarnations[0].lane_incarnation,
        original_context.route_incarnations[0].lane_incarnation,
        "same numeric lane id must receive a distinct incarnation"
    );
    assert!(
        !queue.has_revalidatable_durable_plan_claim_with_state(
            &tx,
            &state,
            &plan,
            &original_context,
        ),
        "same lane id with a new active incarnation must not reuse the old claim"
    );
    let recreated_retry_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &original_context,
        )
        .expect_err("same-ID ABA must invalidate a same-process durable-claim retry");
    assert!(matches!(
        recreated_retry_error.err,
        Error::UnresolvedRoute { ref reason }
            if reason.contains("active lane incarnation")
    ));
    assert_eq!(queue.active_len(), 1);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("stale-incarnation journal metadata after rejected retry")
            .len(),
        original_journal_len,
        "incarnation-conflicting retry must not append another Put"
    );
    drop(queue);

    let replay_queue = make_queue();
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen stale-incarnation journal"
        ),
        1
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("recreated lane incarnation must fail startup without rebinding");
    assert!(
        error
            .to_string()
            .contains("retaining immutable ownership evidence"),
        "unexpected ABA replay error: {error}"
    );
    assert!(!replay_queue.txs.contains_key(&hash));
    assert!(replay_queue.durable_plan_claims.get(&hash).is_none());
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "retained stale-incarnation journal",
            "count live records"
        ),
        1
    );
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("retained incarnation journal metadata")
            .len(),
        original_journal_len,
        "ABA rejection must not append, replace, or remove the old claim"
    );
}

#[test]
fn v4_replay_revalidates_original_generation_across_height_advance() {
    let (_dir, journal_path) = temp_plan_journal("height-advance-v4.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![0x99; 32], iroha_crypto::Algorithm::Ed25519);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(PeerId::new(validator_key.public_key().clone()));
        topology.commit();
    }
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_113));
    let make_queue = || single_lane_routed_queue(&time_source);
    let queue = make_queue();
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install V4 height-advance journal",
    );
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve original-height route");
    let original_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture original-height context");
    let original_claim = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx,
            &state,
            plan,
            &original_context,
        )
        .expect("persist original-height claim");
    drop(queue);

    seed_committed_height_for_queue_test(&state, 2);
    let rotated_validator =
        iroha_crypto::KeyPair::from_seed(vec![0x9B; 32], iroha_crypto::Algorithm::Ed25519);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(PeerId::new(rotated_validator.public_key().clone()));
        topology.commit();
    }
    let replay_queue = make_queue();
    open_plan_journal(
        &replay_queue,
        &journal_path,
        true,
        "reopen V4 height-advance journal",
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("replay against a later committed height");
    assert_eq!(summary.replayed, 1);
    assert!(replay_queue.txs.contains_key(&hash));
    let rebuilt = replay_queue
        .durable_plan_claims
        .get(&hash)
        .expect("rebuild original durable claim");
    assert_eq!(rebuilt.admission_context, original_context);
    assert_eq!(
        rebuilt.enqueue_timestamp_ms,
        original_claim.enqueue_timestamp_ms
    );
    assert_ne!(
        rebuilt.admission_context.route_incarnations[0].validator_set_hash,
        HashOf::new(&vec![PeerId::new(rotated_validator.public_key().clone())]),
        "ordinary roster rotation must retain the exact acknowledged roster binding"
    );
}

#[test]
fn v4_replay_preserves_immutable_admitted_plan_across_router_policy_drift() {
    let (_dir, journal_path) = temp_plan_journal("immutable-plan-policy-drift-v4.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    install_single_validator_topology_for_queue_test(&state, 0xBD);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_417));
    let admitted_route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    let current_route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::new(91));
    let mutable_router = Arc::new(MutableRouter::new(admitted_route));
    let make_queue = || {
        let router: Arc<dyn LaneRouter> = mutable_router.clone();
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[])
    };
    let queue = make_queue();
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install immutable-plan journal",
    );
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let admitted_plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve admitted plan");
    let admitted_context = queue
        .plan_admission_context_with_state(&state, &admitted_plan)
        .expect("capture admitted plan context");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            admitted_plan.clone(),
            &admitted_context,
        )
        .expect("persist immutable admitted plan");
    let original_len = fs::metadata(&journal_path)
        .expect("immutable-plan journal metadata")
        .len();
    drop(queue);

    mutable_router.set(current_route);
    let replay_queue = make_queue();
    open_plan_journal(
        &replay_queue,
        &journal_path,
        true,
        "reopen immutable-plan journal",
    );
    assert_eq!(
        replay_queue
            .route_plan_with_state(&tx, &state)
            .expect("resolve current policy")
            .coordinator_route(),
        current_route
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("policy drift must not mutate acknowledged ownership");
    assert_eq!(summary.replayed, 1);
    assert_eq!(
        *replay_queue
            .routing_plans
            .get(&hash)
            .expect("replayed immutable plan"),
        admitted_plan
    );
    assert_eq!(
        replay_queue
            .durable_plan_claims
            .get(&hash)
            .expect("replayed immutable claim")
            .admission_context,
        admitted_context
    );
    assert_eq!(
        fs::metadata(&journal_path)
            .expect("immutable-plan journal after replay")
            .len(),
        original_len,
        "router policy drift must not append a replacement or tombstone the admitted plan"
    );
}

#[test]
fn strict_queue_plan_journal_rejects_before_required_startup_installation() {
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for canonical single-lane route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA1);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue = Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);

    let startup_pending = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &startup_pending);
    let startup_pending_plan = queue
        .route_plan_with_state(&startup_pending, &state)
        .expect("route startup-pending transaction");
    let startup_pending_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(
            startup_pending,
            &state,
            startup_pending_plan,
        )
        .expect_err("strict admission requires an installed journal");
    assert!(matches!(
        startup_pending_error.err,
        Error::PlanJournalDurabilityRejected { ref reason }
            if reason.contains("startup is incomplete")
    ));
    assert_eq!(queue.active_len(), 0);
    assert!(!queue.plan_journal_durability_faulted());
}

#[test]
fn journal_backed_admission_faults_never_acknowledge_and_recover_zero_or_one_owner() {
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for canonical single-lane route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xAD);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let cases = [
        (
            "prewrite",
            vec![QueuePlanJournalTestFault::ReplaceBeforeAppend],
            false,
            0,
            false,
        ),
        (
            "partial",
            vec![QueuePlanJournalTestFault::ReplacePartialWrite],
            true,
            0,
            true,
        ),
        (
            "complete-write",
            vec![QueuePlanJournalTestFault::ReplaceAfterFullWrite],
            true,
            1,
            true,
        ),
        (
            "file-sync",
            vec![QueuePlanJournalTestFault::ReplaceSync],
            true,
            1,
            true,
        ),
        (
            "parent-sync",
            vec![QueuePlanJournalTestFault::ReplaceParentSync],
            true,
            1,
            true,
        ),
    ];

    for (label, faults, expect_indeterminate, expected_replayable, expect_faulted) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal_path = dir.path().join(format!("optional-{label}.norito"));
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
            "install journal-backed admission journal",
        );
        let empty_journal_len = fs::metadata(&journal_path)
            .expect("journal-backed admission baseline metadata")
            .len();
        queue.inject_plan_journal_fault_script(faults);

        let tx = accepted_tx_by_someone(&time_source);
        register_accepted_tx_authority_for_queue_test(&mut state, &tx);
        let hash = tx.hash();
        let plan = queue.route_plan_with_state(&tx, &state).expect("route");
        let error = queue
            .push_with_lane_with_state_and_routing_plan(tx, &state, plan)
            .expect_err("journal-backed admission must propagate durability faults");

        match error.err {
            Error::PlanJournalDurabilityIndeterminate {
                transaction_hash, ..
            } => {
                assert!(
                    expect_indeterminate,
                    "unexpected indeterminate outcome for {label}"
                );
                assert_eq!(transaction_hash, hash);
            }
            Error::PlanJournalDurabilityRejected { .. } => assert!(
                !expect_indeterminate,
                "unexpected definite rejection for {label}"
            ),
            other => panic!("unexpected journal-backed admission error for {label}: {other:?}"),
        }
        assert_eq!(queue.active_len(), 0, "failed admission leaked for {label}");
        assert!(
            !queue.txs.contains_key(&hash),
            "failed admission retained process ownership for {label}"
        );
        assert!(
            !queue.routing_decisions.contains_key(&hash)
                && !queue.routing_plans.contains_key(&hash)
                && !queue.durable_plan_claims.contains_key(&hash),
            "failed admission retained partial routing or durable-claim indexes for {label}"
        );
        assert!(
            !queue.fifo_order_by_hash.contains_key(&hash)
                && !queue.queued_tx_enqueued_at_ms.contains_key(&hash)
                && !queue.durability_transition_active(&hash),
            "failed admission retained FIFO identity, visibility, or a transition fence for {label}"
        );
        assert!(
            !queue.accepted_work_validation_faulted(),
            "a journal outcome must not be misclassified as immutable-content corruption for {label}"
        );
        assert_eq!(
            queue.plan_journal_durability_faulted(),
            expect_faulted,
            "unexpected journal fault state for {label}"
        );
        if label == "prewrite" {
            assert_eq!(
                fs::metadata(&journal_path)
                    .expect("prewrite journal metadata")
                    .len(),
                empty_journal_len,
                "prewrite rejection must leave the bootstrap-only journal unchanged"
            );
        }
        drop(queue);

        let replay_queue = Queue::test_with_router_for_routes(
            config_factory(),
            &time_source,
            Arc::clone(&router),
            &[],
        );
        assert_eq!(
            open_plan_journal(
                &replay_queue,
                &journal_path,
                true,
                "repair and reopen journal-backed admission journal"
            ),
            expected_replayable,
            "unexpected recovered live record count for {label}"
        );
        let summary = replay_queue
            .replay_plan_journal(&state)
            .expect("reconcile journal-backed admission journal");
        assert_eq!(summary.replayed, expected_replayable);
        assert_eq!(replay_queue.active_len(), expected_replayable);
        assert_eq!(
            replay_queue.txs.contains_key(&hash),
            expected_replayable == 1,
            "restart ownership must match exact durable evidence for {label}"
        );
    }
}

#[test]
fn strict_queue_plan_journal_partial_write_is_indeterminate_and_repairs_without_live_record() {
    let (_dir, journal_path) = temp_plan_journal("strict_queue_plan_write_failure.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA2);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router.clone(), &[]);
    open_plan_journal(&queue, &journal_path, true, "install journal");
    queue.inject_plan_journal_fault(QueuePlanJournalTestFault::ReplacePartialWrite);

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    let error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(tx, &state, plan)
        .expect_err("an injected partial replacement write must be indeterminate");

    assert!(matches!(
        error.err,
        Error::PlanJournalDurabilityIndeterminate {
            transaction_hash,
            ..
        } if transaction_hash == hash
    ));
    assert!(queue.plan_journal_durability_faulted());
    let next_tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &next_tx);
    let next_plan = queue
        .route_plan_with_state(&next_tx, &state)
        .expect("route after write failure");
    let next_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(next_tx, &state, next_plan)
        .expect_err("a torn journal tail must poison later strict admission");
    assert!(matches!(
        next_error.err,
        Error::PlanJournalDurabilityRejected { ref reason }
            if reason.contains("restart recovery")
    ));
    assert_eq!(queue.active_len(), 0);
    drop(queue);

    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen journal after write failure"
        ),
        0
    );
}

#[test]
fn strict_queue_plan_journal_sync_failure_is_indeterminate_and_replays_exact_put() {
    let (_dir, journal_path) = temp_plan_journal("strict_queue_plan_sync_failure.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA3);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router.clone(), &[]);
    open_plan_journal(&queue, &journal_path, true, "install journal");
    queue.inject_plan_journal_fault(QueuePlanJournalTestFault::ReplaceSync);

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    let error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(tx, &state, plan)
        .expect_err("an injected replacement sync failure must be indeterminate");

    assert!(matches!(
        error.err,
        Error::PlanJournalDurabilityIndeterminate {
            transaction_hash,
            ..
        } if transaction_hash == hash
    ));
    assert_eq!(queue.active_len(), 0);
    assert!(queue.plan_journal_durability_faulted());

    let next_tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &next_tx);
    let next_plan = queue
        .route_plan_with_state(&next_tx, &state)
        .expect("route after indeterminate sync");
    let next_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(next_tx, &state, next_plan)
        .expect_err("an indeterminate sync must fault later strict admission");
    assert!(matches!(
        next_error.err,
        Error::PlanJournalDurabilityRejected { ref reason }
            if reason.contains("restart recovery")
    ));
    drop(queue);

    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen journal after sync failure"
        ),
        1,
        "the complete replacement Put must be reconciled after restart"
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("replay complete Put after indeterminate sync");
    assert_eq!(summary.replayed, 1);
    assert!(replay_queue.txs.contains_key(&hash));
}

#[test]
fn strict_queue_plan_journal_full_write_ambiguity_replays_exact_put() {
    let dir = tempfile::tempdir().expect("tempdir");
    let journal_path = dir
        .path()
        .join("strict_queue_plan_full_write_ambiguity.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA4);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router.clone(), &[]);
    open_plan_journal(&queue, &journal_path, true, "install journal");
    queue.inject_plan_journal_fault(QueuePlanJournalTestFault::ReplaceAfterFullWrite);

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let entrypoint = tx.entrypoint().clone();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    let error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(tx, &state, plan.clone())
        .expect_err("a complete replacement write without durability proof must be unknown");

    assert!(matches!(
        error.err,
        Error::PlanJournalDurabilityIndeterminate {
            transaction_hash,
            ..
        } if transaction_hash == hash
    ));
    assert!(queue.plan_journal_durability_faulted());
    assert_eq!(
        queue.active_len(),
        0,
        "the uncertain admission must relinquish in-memory queue ownership"
    );
    drop(queue);

    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen outcome-unknown journal"
        ),
        1,
        "the complete replacement Put must survive process restart"
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("reconcile outcome-unknown Put");
    assert_eq!(summary.replayed, 1);
    let replayed = replay_queue
        .txs
        .get(&hash)
        .expect("reconciled exact transaction");
    assert_eq!(replayed.value().as_accepted().entrypoint(), &entrypoint);
    assert_eq!(
        *replay_queue
            .routing_plans
            .get(&hash)
            .expect("reconciled exact routing plan"),
        plan
    );
}

#[test]
fn strict_queue_plan_journal_parent_sync_failure_is_indeterminate_and_faults_queue() {
    let dir = tempfile::tempdir().expect("tempdir");
    let journal_path = dir
        .path()
        .join("strict_queue_plan_parent_sync_failure.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA5);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue = Arc::new(Queue::test_with_router_for_routes(
        config_factory(),
        &time_source,
        Arc::clone(&router),
        &[],
    ));
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let already_queued = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &already_queued);
    let already_queued_hash = already_queued.hash();
    let already_queued_entrypoint = already_queued.entrypoint().clone();
    let already_queued_plan = queue
        .route_plan_with_state(&already_queued, &state)
        .expect("route existing transaction");
    queue
        .push_with_lane_with_state_and_routing_plan(
            already_queued,
            &state,
            already_queued_plan.clone(),
        )
        .expect("admit existing transaction before durability fault");
    queue.inject_plan_journal_fault(QueuePlanJournalTestFault::ReplaceParentSync);

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.as_ref().hash();
    let entrypoint = tx.entrypoint().clone();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    let error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(tx, &state, plan.clone())
        .expect_err("failed replacement parent sync must be indeterminate");

    assert!(matches!(
        error.err,
        Error::PlanJournalDurabilityIndeterminate {
            transaction_hash,
            ..
        } if transaction_hash == hash
    ));
    assert!(queue.plan_journal_durability_faulted());
    assert!(queue.transaction_selection_durability_faulted());
    assert_eq!(
        queue.active_len(),
        1,
        "the failed strict admission must not disturb earlier queue ownership"
    );
    assert!(
        queue.pressure_snapshot().saturated_by_count,
        "sticky durability ambiguity must surface through the bounded pressure snapshot"
    );
    assert!(
        queue.current_backpressure().is_saturated(),
        "the published backpressure state must stop upstream admission"
    );
    assert_eq!(
        queue.pop_queued_hash(),
        None,
        "global selection must remain stopped while journal outcome is ambiguous"
    );
    assert!(
        queue.txs.contains_key(&already_queued_hash),
        "stopped selection must retain the earlier transaction"
    );
    assert!(
        queue.lane_has_pending_work(
            LaneId::new(97),
            DataSpaceId::new(97),
            Hash::new(b"queue-plan-journal-fault-drain-probe"),
        ),
        "drain validation must fail closed for every lane while ownership is ambiguous"
    );
    let mut global = Vec::new();
    queue.get_transactions_for_block_with_state(&state, nonzero!(1_usize), &mut global);
    assert!(
        global.is_empty(),
        "the public global carrier selection path must remain stopped"
    );
    assert!(matches!(
        queue.reserve_transactions_for_lane(
            &state,
            lane_reservation_scope(
                &state,
                b"plan-journal-fault-owner",
                b"plan-journal-fault-proposal",
            ),
            nonzero!(1_usize),
        ),
        Err(LaneQueueReservationError::DurabilityFault)
    ));
    assert!(
        queue.txs.contains_key(&already_queued_hash),
        "neither public selection path may consume earlier ordinary ownership"
    );

    let next_tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &next_tx);
    let next_plan = queue
        .route_plan_with_state(&next_tx, &state)
        .expect("route after indeterminate durability");
    let next_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(next_tx, &state, next_plan)
        .expect_err("sticky durability fault must reject later admission");
    assert!(matches!(
        next_error.err,
        Error::PlanJournalDurabilityRejected { ref reason }
            if reason.contains("restart recovery")
    ));

    drop(queue);

    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen parent-sync-ambiguous journal"
        ),
        2,
        "both complete Put records must remain live after process restart"
    );
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "installed replay journal",
            "count live parent-sync-ambiguous records"
        ),
        2
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("reconcile both complete Put records");
    assert_eq!(summary.records, 2);
    assert_eq!(summary.replayed, 2);
    assert_eq!(summary.tombstoned_committed, 0);
    assert_eq!(summary.tombstoned_expired, 0);
    assert_eq!(
        replay_queue.active_len(),
        2,
        "each live Put must regain queue ownership exactly once"
    );
    assert_eq!(replay_queue.queued_len(), 2);
    let replayed_already_queued = replay_queue
        .txs
        .get(&already_queued_hash)
        .expect("earlier transaction must regain ownership");
    assert_eq!(
        replayed_already_queued.value().as_accepted().entrypoint(),
        &already_queued_entrypoint
    );
    assert_eq!(
        *replay_queue
            .routing_plans
            .get(&already_queued_hash)
            .expect("earlier transaction routing plan"),
        already_queued_plan
    );
    drop(replayed_already_queued);
    let replayed_ambiguous = replay_queue
        .txs
        .get(&hash)
        .expect("parent-sync-ambiguous transaction must regain ownership");
    assert_eq!(
        replayed_ambiguous.value().as_accepted().entrypoint(),
        &entrypoint
    );
    assert_eq!(
        *replay_queue
            .routing_plans
            .get(&hash)
            .expect("parent-sync-ambiguous transaction routing plan"),
        plan
    );
}

#[test]
fn queue_plan_journal_replay_tombstones_only_committed_and_expired_records() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_terminal_outcomes.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![0x96; 32], iroha_crypto::Algorithm::Ed25519);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(PeerId::new(validator_key.public_key().clone()));
        topology.commit();
    }
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let mut config = config_factory();
    config.capacity = nonzero!(8_usize);
    let queue = Queue::test_with_router_for_routes(config, &time_source, Arc::clone(&router), &[]);
    open_plan_journal(&queue, &journal_path, true, "install outcome journal");
    let plan = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    let admission_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture replay fixture admission context");

    let committed = accepted_tx_by_someone(&time_source);
    let expired = accepted_tx_by_someone(&time_source);
    let terminal_enqueue_timestamp_ms = Queue::duration_to_millis(time_source.get_unix_time());
    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(committed.hash(), nonzero!(1_usize));
        transactions.commit().expect("commit replay fixture hash");
    }

    time_handle.advance(config.transaction_time_to_live + Duration::from_millis(1));
    let accepted = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &accepted);
    let accepted_hash = accepted.hash();
    let accepted_enqueue_timestamp_ms = Queue::duration_to_millis(time_source.get_unix_time());

    let records = [
        QueuePlanJournalRecordV4::new(
            committed.entrypoint().clone(),
            plan.clone(),
            admission_context.clone(),
            terminal_enqueue_timestamp_ms,
            None,
        ),
        QueuePlanJournalRecordV4::new(
            expired.entrypoint().clone(),
            plan.clone(),
            admission_context.clone(),
            terminal_enqueue_timestamp_ms,
            None,
        ),
        QueuePlanJournalRecordV4::new(
            accepted.entrypoint().clone(),
            plan,
            admission_context,
            accepted_enqueue_timestamp_ms,
            None,
        ),
    ];
    {
        let mut journal_guard = queue.plan_journal.lock();
        let journal = journal_guard.as_mut().expect("installed outcome journal");
        let mut flush = QueuePlanJournalFlush::default();
        for record in records {
            flush = flush.combine(
                journal
                    .put_deferred_flush(record)
                    .expect("append replay outcome"),
            );
        }
        journal.flush_deferred(flush).expect("sync replay outcomes");
    }
    drop(queue);

    let replay_queue = Queue::test_with_router_for_routes(config, &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "reopen outcome journal"),
        3
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("replay terminal outcomes");

    assert_eq!(
        summary,
        QueuePlanJournalReplaySummary {
            records: 3,
            replayed: 1,
            tombstoned_committed: 1,
            tombstoned_expired: 1,
            tombstoned_conflicting_global_admission: 0,
        }
    );
    assert_eq!(replay_queue.active_len(), 1);
    assert!(replay_queue.txs.contains_key(&accepted_hash));
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "installed replay journal",
            "count surviving replay record"
        ),
        1,
        "only committed and expired records may be durably tombstoned"
    );
}

#[test]
fn exact_queue_plan_rejection_leaves_same_plan_aba_successor_untouched() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_exact_rejection_aba.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    install_single_validator_topology_for_queue_test(&state, 0xB7);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue = Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    open_plan_journal(&queue, &journal_path, true, "install journal");

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let entrypoint = tx.entrypoint().clone();
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("route transaction");
    let context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture admission context");
    let enqueue_timestamp_ms = queue.queue_plan_admission_timestamp_ms();
    let original_binding = crate::torii_proxy::QueuePlanAdmissionBindingV2::new(
        state.chain_id_ref(),
        &entrypoint,
        &plan,
        context.clone(),
        enqueue_timestamp_ms,
    )
    .expect("build original binding");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_global_admission_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &original_binding,
        )
        .expect("admit original binding");

    let successor_binding = crate::torii_proxy::QueuePlanAdmissionBindingV2::new(
        state.chain_id_ref(),
        &entrypoint,
        &plan,
        context.clone(),
        enqueue_timestamp_ms.saturating_add(1),
    )
    .expect("build successor binding");
    assert_eq!(
        original_binding.routing_plan_digest,
        successor_binding.routing_plan_digest
    );
    assert_ne!(
        original_binding.journal_record_digest,
        successor_binding.journal_record_digest
    );
    let successor_record = QueuePlanJournalRecordV4::new(
        entrypoint,
        plan.clone(),
        context.clone(),
        enqueue_timestamp_ms.saturating_add(1),
        Some(successor_binding.global_admission_identity()),
    );
    assert_eq!(
        successor_record
            .claim_digest()
            .expect("hash successor record"),
        successor_binding.journal_record_digest
    );
    queue
        .plan_journal
        .lock()
        .as_mut()
        .expect("installed journal")
        .replace_strict_durable(successor_record.clone())
        .expect("durably replace with ABA successor");
    queue.durable_plan_claims.insert(
        hash,
        QueuePlanDurableClaimIndexEntry {
            entrypoint_hash: successor_binding.entrypoint_hash.clone(),
            signed_transaction_hash: successor_binding.signed_transaction_hash.clone(),
            routing_plan: plan,
            admission_context: context,
            global_admission_identity: Some(successor_binding.global_admission_identity()),
            enqueue_timestamp_ms: enqueue_timestamp_ms.saturating_add(1),
            journal_record_digest: successor_binding.journal_record_digest,
        },
    );

    assert!(
        !queue
            .reject_exact_queue_plan_admission_claim(&original_binding)
            .expect("delayed original rejection is idempotent"),
        "a delayed old binding must not remove its same-plan ABA successor"
    );
    assert!(queue.txs.contains_key(&hash));
    assert_eq!(queue.active_len(), 1);
    assert_eq!(
        queue
            .durable_plan_claims
            .get(&hash)
            .expect("successor durable claim")
            .global_admission_binding()
            .expect("rebuild successor binding"),
        successor_binding
    );
    assert_eq!(
        queue
            .plan_journal
            .lock()
            .as_ref()
            .expect("installed journal")
            .replay()
            .expect("replay successor owner"),
        vec![successor_record]
    );

    assert!(
        queue
            .reject_exact_queue_plan_admission_claim(&successor_binding)
            .expect("reject exact successor"),
        "the exact live binding must be durably removed"
    );
    assert!(!queue.txs.contains_key(&hash));
    assert_eq!(queue.active_len(), 0);
    assert!(
        queue
            .plan_journal
            .lock()
            .as_ref()
            .expect("installed journal")
            .replay()
            .expect("replay exact removal")
            .is_empty()
    );
}

#[test]
fn strict_global_admission_rejects_self_consistent_noncanonical_request_identity() {
    let (_dir, journal_path) = temp_plan_journal("queue-plan-noncanonical-request.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply authoritative legacy-default fixture");
    install_single_validator_topology_for_queue_test(&state, 0xB8);
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install strict queue-plan journal",
    );
    let transaction = accepted_tx_by_someone(&time_source);
    let routing_plan = queue
        .route_plan_with_state(&transaction, &state)
        .expect("route strict admission fixture");
    let admission_context = queue
        .plan_admission_context_with_state(&state, &routing_plan)
        .expect("capture strict admission context");
    let enqueue_timestamp_ms = queue.queue_plan_admission_timestamp_ms();
    let mut forged = crate::torii_proxy::QueuePlanAdmissionBindingV2::new(
        state.chain_id_ref(),
        transaction.entrypoint(),
        &routing_plan,
        admission_context.clone(),
        enqueue_timestamp_ms,
    )
    .expect("construct canonical binding before mutation");
    forged.request_id = Hash::new(b"self-consistent but noncanonical semantic request");
    forged.journal_record_digest = queue_plan_journal_record_claim_digest(
        transaction.entrypoint().clone(),
        routing_plan.clone(),
        admission_context,
        enqueue_timestamp_ms,
        Some(forged.global_admission_identity()),
    )
    .expect("rebind forged request into an otherwise self-consistent journal claim");

    assert!(
        queue
            .push_with_lane_with_state_and_routing_plan_strict_global_admission_claim(
                transaction,
                &state,
                routing_plan,
                &forged,
            )
            .is_err(),
        "the core admission seam must invoke the shared semantic-identity kernel"
    );
    assert_eq!(queue.active_len(), 0);
    assert!(queue.durable_plan_claims.is_empty());
    assert!(
        queue
            .plan_journal
            .lock()
            .as_mut()
            .expect("installed strict journal")
            .replay()
            .expect("replay rejected admission")
            .is_empty(),
        "noncanonical semantic identity must cross no durable Put boundary"
    );
}

#[test]
fn queue_plan_journal_replay_retains_current_admission_rejection_and_fails_startup() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_admission_rejection.norito");
    let (policy_authority, policy_keypair) = gen_account_in("wonderland");
    let policy_domain_id = DomainId::try_new("wonderland", "universal").expect("policy domain id");
    let policy_domain = Domain::new(policy_domain_id.clone()).build(&policy_authority);
    let policy_account = Account::new(policy_authority.clone()).build(&policy_authority);
    let policy_asset_definition_id = AssetDefinitionId::new(
        policy_domain_id,
        "replayzkpolicy".parse().expect("policy asset name"),
    );
    let policy_asset_definition = AssetDefinition::numeric(policy_asset_definition_id.clone())
        .with_name(policy_asset_definition_id.name().to_string())
        .confidential_policy(
            iroha_data_model::asset::definition::AssetConfidentialPolicy::convertible(),
        )
        .build(&policy_authority);
    let mut world = World::with([policy_domain], [policy_account], [policy_asset_definition]);
    let mut zk_state = crate::state::ZkAssetState::default();
    zk_state.mode = iroha_data_model::isi::zk::ZkAssetMode::Hybrid;
    zk_state.allow_shield = false;
    zk_state.allow_unshield = true;
    world
        .zk_assets
        .insert(policy_asset_definition_id.clone(), zk_state);
    let mut state = State::new(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0x96);
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let config = config_factory();
    let queue = Queue::test_with_router_for_routes(config, &time_source, Arc::clone(&router), &[]);
    open_plan_journal(
        &queue,
        &journal_path,
        true,
        "install admission-rejection journal",
    );
    let plan = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    let admission_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture replay fixture admission context");
    let committed = accepted_tx_by(policy_authority.clone(), &policy_keypair, &time_source);
    let committed_hash = committed.hash();
    persist_plan_journal_record(
        &queue,
        &committed,
        &plan,
        &admission_context,
        &time_source,
        "persist committed terminal replay fixture",
    );
    time_handle.advance(Duration::from_millis(1));
    let accepted = accepted_tx_by(policy_authority.clone(), &policy_keypair, &time_source);
    let accepted_hash = accepted.hash();
    persist_plan_journal_record(
        &queue,
        &accepted,
        &plan,
        &admission_context,
        &time_source,
        "persist valid replay prefix fixture",
    );
    let rejected = accepted_tx_with(
        policy_authority.clone(),
        &policy_keypair,
        &time_source,
        vec![InstructionBox::from(
            iroha_data_model::isi::zk::Shield::new(
                policy_asset_definition_id,
                policy_authority,
                10_u128,
                [3; 32],
                iroha_data_model::confidential::ConfidentialEncryptedPayload::default(),
            ),
        )],
        Metadata::default(),
    );
    let rejected_hash = rejected.hash();
    persist_plan_journal_record(
        &queue,
        &rejected,
        &plan,
        &admission_context,
        &time_source,
        "persist admission-rejection fixture",
    );
    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(committed_hash, nonzero!(1_usize));
        transactions
            .commit()
            .expect("commit terminal replay fixture identity");
    }
    drop(queue);

    let replay_queue = Queue::test_with_router_for_routes(config, &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen admission-rejection journal"
        ),
        3
    );
    let error = replay_queue
        .replay_plan_journal(&state)
        .expect_err("a current admission failure must abort startup");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        error.to_string().contains("failed current admission")
            && error.to_string().contains("retaining its durable record"),
        "unexpected replay error: {error}"
    );
    assert_eq!(replay_queue.active_len(), 0);
    assert!(!replay_queue.txs.contains_key(&committed_hash));
    assert!(!replay_queue.txs.contains_key(&accepted_hash));
    assert!(!replay_queue.txs.contains_key(&rejected_hash));
    assert!(replay_queue.durable_plan_claims.is_empty());
    assert!(replay_queue.tx_hashes.is_empty());
    assert!(replay_queue.tx_gossip.is_empty());
    assert_eq!(
        live_plan_journal_record_count(
            &replay_queue,
            "installed replay journal",
            "count retained admission-rejection record"
        ),
        3,
        "a later admission failure must retain terminal and live durable owners without publishing or tombstoning a prefix"
    );
}
