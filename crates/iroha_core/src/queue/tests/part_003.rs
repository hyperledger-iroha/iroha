#[test]
fn compute_tx_encoded_len_matches_payload() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let expected = tx.entrypoint_bytes().len();
    assert_eq!(Queue::compute_tx_encoded_len(&tx), expected);
}

#[test]
fn retained_byte_cost_floor_scales_with_incoming_count() {
    let one = Queue::retained_byte_cost_floor_for_transactions(1);
    assert!(one > 0, "each incoming tx must carry a non-zero floor");
    assert_eq!(Queue::retained_byte_cost_floor_for_transactions(0), 0);
    assert_eq!(Queue::retained_byte_cost_floor_for_transactions(3), one * 3);
}

#[test]
fn queue_rejects_unregistered_authority_before_expensive_admission() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let key_pair = checked_random_queue_keypair();
    let authority = AccountId::new(key_pair.public_key().clone());
    assert!(state.view().world().accounts().get(&authority).is_none());

    let tx = accepted_tx_with(
        authority.clone(),
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "unregistered authority".into(),
        ))],
        Metadata::default(),
    );
    let failure = queue
        .push(tx, state.view())
        .expect_err("ordinary unregistered authority must fail at queue admission");
    assert!(matches!(
        failure.err,
        Error::UnregisteredAuthority {
            authority: rejected
        } if rejected == authority
    ));
    assert_eq!(queue.active_len(), 0);
}

#[test]
fn queue_preserves_self_registration_bootstrap() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let key_pair = checked_random_queue_keypair();
    let authority = AccountId::new(key_pair.public_key().clone());
    let tx = accepted_tx_with(
        authority.clone(),
        &key_pair,
        &time_source,
        vec![InstructionBox::from(Register::account(Account::new(
            authority,
        )))],
        Metadata::default(),
    );

    queue
        .push(tx, state.view())
        .expect("exact self-registration remains the intentional bootstrap exception");
    assert_eq!(queue.active_len(), 1);
}

#[test]
fn retained_byte_budget_rejects_before_count_capacity_and_releases_on_remove() {
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.as_ref().hash();
    let first_cost = Queue::retained_byte_cost(Queue::compute_tx_encoded_len(&first));
    let mut cfg = config_factory();
    cfg.capacity = nonzero!(16_usize);
    cfg.capacity_per_user = nonzero!(16_usize);
    cfg.max_retained_bytes = NonZeroU64::new(first_cost).expect("non-zero retained cost");

    let queue = Queue::test(cfg, &time_source);
    queue
        .push(first, state.view())
        .expect("first tx fits budget");
    assert_eq!(queue.retained_bytes(), first_cost);

    let pressure = queue.pressure_snapshot();
    assert!(pressure.saturated_by_bytes);
    assert!(!pressure.saturated_by_count);
    assert!(queue.current_backpressure().is_saturated());

    let second = accepted_tx_by_someone(&time_source);
    let err = queue
        .push(second, state.view())
        .expect_err("byte budget should reject second tx before count capacity");
    assert!(matches!(err.err, Error::Full));
    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.retained_bytes(), first_cost);

    assert_eq!(
        queue.remove_committed_hashes(std::iter::once(first_hash), None),
        1
    );
    assert_eq!(queue.retained_bytes(), 0);
    assert!(!queue.pressure_snapshot().saturated_by_bytes);
}

#[test]
fn queue_plan_journal_install_is_startup_only_and_rejection_does_not_touch_disk() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let make_queue = || single_lane_routed_queue(&time_source);

    let active_queue = make_queue();
    let active_tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &active_tx);
    active_queue
        .push(active_tx, state.view())
        .expect("seed pre-install queue ownership");
    let active_path = dir.path().join("active-queue.norito");
    let active_error = active_queue
        .install_plan_journal(&active_path, 1024 * 1024, true)
        .expect_err("journal installation after queue admission must fail");
    assert_eq!(active_error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(active_error.to_string().contains("startup-only"));
    assert!(
        !active_path.exists(),
        "rejection must precede file creation"
    );
    assert!(active_queue.plan_journal.lock().is_none());
    assert_eq!(active_queue.active_len(), 1);

    let claimed_queue = make_queue();
    let claimed_tx = accepted_tx_by_someone(&time_source);
    let claimed_hash = claimed_tx.hash();
    let claimed_plan =
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    claimed_queue.durable_plan_claims.insert(
        claimed_hash,
        QueuePlanDurableClaimIndexEntry {
            entrypoint_hash: claimed_tx.hash_as_entrypoint(),
            signed_transaction_hash: exact_signed_transaction_hash(claimed_tx.entrypoint()),
            routing_plan: claimed_plan.clone(),
            admission_context: synthetic_queue_plan_admission_context(&claimed_plan),
            global_admission_identity: None,
            enqueue_timestamp_ms: 0,
            journal_record_digest: Hash::new(b"orphan durable claim"),
        },
    );
    let claimed_path = dir.path().join("durable-claim.norito");
    let claimed_error = claimed_queue
        .install_plan_journal(&claimed_path, 1024 * 1024, true)
        .expect_err("journal installation over a durable-claim index must fail");
    assert_eq!(claimed_error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(claimed_error.to_string().contains("startup-only"));
    assert!(
        !claimed_path.exists(),
        "rejection must precede file creation"
    );
    assert!(claimed_queue.plan_journal.lock().is_none());
    assert_eq!(claimed_queue.active_len(), 0);
    assert!(
        claimed_queue
            .durable_plan_claims
            .contains_key(&claimed_hash)
    );
}

#[test]
fn queue_plan_journal_replays_matching_plan_after_restart() {
    let (_dir, journal_path) = temp_plan_journal("queue_plan_journal.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA7);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router.clone(), &[]);
    assert_eq!(
        open_plan_journal(&queue, &journal_path, true, "install journal"),
        0
    );

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    let payload = tx.entrypoint_bytes();
    queue
        .push_with_gossip_payload_with_state_and_routing_plan(
            tx,
            &state,
            plan.clone(),
            Some(payload.clone()),
        )
        .expect("push with plan");
    let journal_len_before_replay = std::fs::metadata(&journal_path)
        .expect("journal metadata before replay")
        .len();
    drop(queue);

    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(&replay_queue, &journal_path, true, "install replay journal"),
        1
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("replay journal");

    assert_eq!(summary.records, 1);
    assert_eq!(summary.replayed, 1);
    let journal_len_after_replay = std::fs::metadata(&journal_path)
        .expect("journal metadata after replay")
        .len();
    assert_eq!(
        journal_len_after_replay, journal_len_before_replay,
        "journal replay must not duplicate already-durable put records"
    );
    assert!(replay_queue.txs.contains_key(&hash));
    assert_eq!(
        *replay_queue
            .routing_plans
            .get(&hash)
            .expect("replayed plan"),
        plan
    );
    let replayed_tx = replay_queue.txs.get(&hash).expect("replayed transaction");
    assert_eq!(
        replayed_tx
            .value()
            .as_accepted()
            .entrypoint_bytes()
            .as_slice(),
        payload.as_slice()
    );
}

#[test]
fn strict_queue_plan_journal_admission_replays_exact_transaction_after_restart() {
    let (_dir, journal_path) = temp_plan_journal("strict_queue_plan_journal.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    install_single_validator_topology_for_queue_test(&state, 0xA0);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let router: Arc<dyn LaneRouter> = single_lane_router();
    let queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router.clone(), &[]);
    open_plan_journal(&queue, &journal_path, false, "install journal");

    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let hash = tx.hash();
    let entrypoint = tx.entrypoint().clone();
    let entrypoint_bytes =
        norito::to_bytes(&entrypoint).expect("encode exact submitted entrypoint");
    let plan = queue.route_plan_with_state(&tx, &state).expect("route");
    queue
        .push_with_lane_with_state_and_routing_plan_strict_durable(tx, &state, plan.clone())
        .expect("strict durable admission");

    // Reopen before the admitted queue (and its file handle) is dropped. This models a crash
    // at the acknowledgement boundary: replay must not depend on a graceful close flush.
    let replay_queue =
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[]);
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            false,
            "install replay journal"
        ),
        1
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("replay strict journal");

    assert_eq!(summary.records, 1);
    assert_eq!(summary.replayed, 1);
    let replayed = replay_queue.txs.get(&hash).expect("replayed transaction");
    assert_eq!(replayed.value().as_accepted().entrypoint(), &entrypoint);
    assert_eq!(
        norito::to_bytes(replayed.value().as_accepted().entrypoint())
            .expect("encode replayed entrypoint"),
        entrypoint_bytes,
        "crash replay must preserve byte-identical caller-signed transaction material"
    );
    assert_eq!(
        *replay_queue
            .routing_plans
            .get(&hash)
            .expect("replayed routing plan"),
        plan
    );
}

#[test]
fn queue_plan_admission_context_binds_legacy_topology_and_contiguous_generation() {
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    let validators = (0_u8..4)
        .map(|seed| {
            let key_pair = iroha_crypto::KeyPair::from_seed(
                vec![seed.saturating_add(0x91); 32],
                iroha_crypto::Algorithm::Ed25519,
            );
            PeerId::new(key_pair.public_key().clone())
        })
        .collect::<Vec<_>>();
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        for validator in &validators {
            topology.push(validator.clone());
        }
        topology.commit();
    }
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = single_lane_routed_queue(&time_source);
    let tx = accepted_tx_by_someone(&time_source);
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve legacy single-lane plan");

    let context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture exact queue-plan admission context");

    assert_eq!(context.version, QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2);
    assert_eq!(context.authority_height, 0);
    assert_eq!(context.proposal_height, 1);
    assert_eq!(context.predecessor_block_hash, None);
    assert_eq!(context.routing_plan_digest, plan.digest());
    assert_eq!(context.route_incarnations.len(), 1);
    let coordinator = context
        .route_incarnations
        .first()
        .expect("single plan has one coordinator");
    assert_eq!(coordinator.leg.role, RouteLegRole::Coordinator);
    assert_eq!(coordinator.validator_set_hash, HashOf::new(&validators));
    assert_eq!(coordinator.validator_count, 4);
    assert_eq!(coordinator.durability_threshold, 2);
    assert!(!hash_is_zero(coordinator.lane_incarnation));
    assert_eq!(
        queue.plan_admission_authorities_with_state(
            &state,
            coordinator.leg.route,
            context.proposal_height,
        ),
        validators
    );

    let dynamic_dataspace = DataSpaceId::new(73);
    let dynamic_queue = static_routed_queue(
        config_factory(),
        &time_source,
        RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace),
        &[],
    );
    let dynamic_tx = accepted_tx_by_someone(&time_source);
    let dynamic_plan = dynamic_queue
        .route_plan_with_state(&dynamic_tx, &state)
        .expect("disabled-Nexus legacy default lane permits dynamic dataspaces");
    assert_eq!(
        dynamic_plan.coordinator_route(),
        RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace)
    );
    let dynamic_context = dynamic_queue
        .plan_admission_context_with_state(&state, &dynamic_plan)
        .expect("legacy dynamic-dataspace context must use the default lane incarnation");
    assert_eq!(dynamic_context.route_incarnations.len(), 1);
    assert_eq!(
        dynamic_context.route_incarnations[0].leg.route,
        RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace)
    );
    assert_eq!(
        dynamic_context.route_incarnations[0].lane_incarnation,
        coordinator.lane_incarnation
    );
    assert_eq!(
        dynamic_context.route_incarnations[0].validator_set_hash,
        HashOf::new(&validators)
    );

    seed_committed_height_for_queue_test(&state, 1);
    let height_bound_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture context after one committed predecessor");
    assert_eq!(height_bound_context.authority_height, 1);
    assert_eq!(height_bound_context.proposal_height, 2);
    assert_eq!(
        height_bound_context.predecessor_block_hash,
        Some(HashOf::from_untyped_unchecked(Hash::prehashed(
            [1; Hash::LENGTH]
        )))
    );
}

#[test]
fn strict_durable_claim_rejects_stale_context_before_ownership_and_binds_exact_record() {
    let (_dir, journal_path) = temp_plan_journal("strict-claim-queue-plan-journal.norito");
    let mut state = test_state();
    disable_nexus(
        &mut state,
        "apply disabled Nexus state for legacy route test",
    );
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![0x95; 32], iroha_crypto::Algorithm::Ed25519);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(PeerId::new(validator_key.public_key().clone()));
        topology.commit();
    }
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(731));
    let queue = single_lane_routed_queue(&time_source);
    open_plan_journal(&queue, &journal_path, true, "install strict claim journal");
    let empty_journal_len = std::fs::metadata(&journal_path)
        .expect("strict claim journal baseline metadata")
        .len();
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let entrypoint = tx.entrypoint().clone();
    let entrypoint_hash = entrypoint.hash();
    let signed_transaction_hash = exact_signed_transaction_hash(&entrypoint);
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve exact strict-claim route");
    let exact_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture exact strict-claim context");
    let mut stale_context = exact_context.clone();
    stale_context.route_incarnations[0].lane_incarnation =
        Hash::new(b"stale-queue-plan-incarnation");

    let stale_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &stale_context,
        )
        .expect_err("stale context must fail before durable admission");
    assert!(matches!(
        stale_error.err,
        Error::UnresolvedRoute { ref reason }
            if reason.contains("admission context no longer matches")
    ));
    assert_eq!(queue.active_len(), 0);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("strict claim journal metadata")
            .len(),
        empty_journal_len,
        "stale context must not append a queue-plan record"
    );

    let claim = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx,
            &state,
            plan.clone(),
            &exact_context,
        )
        .expect("exact context must cross the strict durability boundary");
    assert_eq!(claim.version, QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2);
    assert_eq!(claim.context, exact_context);
    assert_eq!(claim.routing_plan, plan.clone());
    assert_eq!(claim.signed_transaction_hash, signed_transaction_hash);
    assert_eq!(claim.entrypoint_hash, entrypoint_hash);
    assert_eq!(
        claim.journal_record_digest,
        queue_plan_journal_record_claim_digest(
            entrypoint,
            plan,
            exact_context,
            claim.enqueue_timestamp_ms,
            claim.global_admission_identity.clone(),
        )
        .expect("reconstruct exact journal-record claim")
    );
    assert_eq!(queue.active_len(), 1);
    assert!(
        std::fs::metadata(&journal_path)
            .expect("strict claim journal metadata after admission")
            .len()
            > empty_journal_len
    );
    let persisted = queue
        .plan_journal
        .lock()
        .as_ref()
        .expect("strict claim journal")
        .replay()
        .expect("replay exact strict claim record");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].routing_plan, claim.routing_plan);
    assert_eq!(persisted[0].admission_context, claim.context);
    assert_eq!(
        persisted[0]
            .claim_digest()
            .expect("digest persisted V4 record"),
        claim.journal_record_digest
    );
}

#[test]
fn strict_durable_claim_retry_survives_height_advance_before_and_after_restart_replay() {
    let (_dir, journal_path) = temp_plan_journal("strict-claim-idempotent-v4.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    let validator_key =
        iroha_crypto::KeyPair::from_seed(vec![0x97; 32], iroha_crypto::Algorithm::Ed25519);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.push(PeerId::new(validator_key.public_key().clone()));
        topology.commit();
    }
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(911));
    let original_route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    let mutable_router = Arc::new(MutableRouter::new(original_route));
    let make_queue = || {
        let router: Arc<dyn LaneRouter> = mutable_router.clone();
        Queue::test_with_router_for_routes(config_factory(), &time_source, router, &[])
    };
    let queue = make_queue();
    open_plan_journal(&queue, &journal_path, true, "install V4 claim journal");
    seed_committed_height_for_queue_test(&state, 1);
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve strict retry route");
    let context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture strict retry context");
    let first = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &context,
        )
        .expect("persist first exact claim");
    assert_eq!(
        queue
            .durable_plan_admission_claim_with_state(&tx, &state)
            .expect("recover exact first public-retry claim"),
        Some(first.clone())
    );
    let first_len = std::fs::metadata(&journal_path)
        .expect("claim journal metadata")
        .len();

    seed_committed_height_for_queue_test(&state, 3);
    let current_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture context after committed-height advance");
    assert_ne!(current_context, context);
    assert_eq!(
        queue
            .durable_plan_admission_claim_with_state(&tx, &state)
            .expect("height drift must recover the original immutable public-retry claim"),
        Some(first.clone())
    );
    assert!(
        queue.has_revalidatable_durable_plan_claim_with_state(&tx, &state, &plan, &context,),
        "an exact still-owned claim must remain retryable after height advance"
    );
    let same_process_retry = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &context,
        )
        .expect("height-advanced lost-response retry must reuse the exact claim");
    assert_eq!(same_process_retry, first);
    assert_eq!(queue.active_len(), 1);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("claim journal metadata after retry")
            .len(),
        first_len,
        "same-process retry must not append a second Put"
    );

    let mut mutated_context = context.clone();
    mutated_context.routing_plan_digest = Hash::new(b"mutated-retry-plan-digest");
    assert!(!queue.has_revalidatable_durable_plan_claim_with_state(
        &tx,
        &state,
        &plan,
        &mutated_context,
    ));
    let mutated_context_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &mutated_context,
        )
        .expect_err("mutated retry context must not reuse or replace the durable claim");
    assert!(matches!(
        mutated_context_error.err,
        Error::UnresolvedRoute { .. }
    ));

    let mutated_plan =
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::new(41)));
    assert!(!queue.has_revalidatable_durable_plan_claim_with_state(
        &tx,
        &state,
        &mutated_plan,
        &context,
    ));
    let mutated_plan_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            mutated_plan,
            &context,
        )
        .expect_err("mutated retry plan must fail closed");
    assert!(matches!(
        mutated_plan_error.err,
        Error::UnresolvedRoute { .. }
    ));

    let mutated_tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &mutated_tx);
    assert!(!queue.has_revalidatable_durable_plan_claim_with_state(
        &mutated_tx,
        &state,
        &plan,
        &context,
    ));
    let mutated_tx_error = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            mutated_tx,
            &state,
            plan.clone(),
            &context,
        )
        .expect_err("a different transaction must not reuse an earlier durable claim");
    assert!(matches!(
        mutated_tx_error.err,
        Error::UnresolvedRoute { ref reason }
            if reason.contains("admission context no longer matches")
    ));

    mutable_router.set(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::new(42)));
    assert_eq!(
        queue
            .durable_plan_admission_claim_with_state(&tx, &state)
            .expect("policy drift must recover the original immutable public-retry claim"),
        Some(first.clone())
    );
    assert!(
        queue.has_revalidatable_durable_plan_claim_with_state(&tx, &state, &plan, &context,),
        "router drift must not invalidate immutable admitted ownership"
    );
    let changed_policy_retry = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &context,
        )
        .expect("routing-policy drift must preserve an old exact durable claim");
    assert_eq!(changed_policy_retry, first);
    mutable_router.set(original_route);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("claim journal metadata after mutation negatives")
            .len(),
        first_len,
        "mutation negatives must not append or replace a durable Put"
    );
    drop(queue);

    let replay_queue = make_queue();
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen V4 claim journal"
        ),
        1
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("rebuild queue and durable-claim index");
    assert_eq!(summary.replayed, 1);
    assert_eq!(replay_queue.active_len(), 1);
    assert!(
        replay_queue.has_revalidatable_durable_plan_claim_with_state(&tx, &state, &plan, &context,),
        "replayed exact claim must remain safely retryable at the advanced height"
    );
    let replay_retry = replay_queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &context,
        )
        .expect("height-advanced restart retry must return rebuilt exact claim");
    assert_eq!(replay_retry, first);
    assert_eq!(replay_queue.active_len(), 1);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("claim journal metadata after restart retry")
            .len(),
        first_len,
        "restart retry must not append a second Put"
    );

    let replay_mutation_error = replay_queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &mutated_context,
        )
        .expect_err("replay must rebuild exact claim identity, not a mutable approximation");
    assert!(matches!(
        replay_mutation_error.err,
        Error::UnresolvedRoute { .. }
    ));
    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(tx.hash(), nonzero!(1_usize));
        transactions
            .commit()
            .expect("commit retried transaction identity");
    }
    assert!(
        !replay_queue
            .has_revalidatable_durable_plan_claim_with_state(&tx, &state, &plan, &context,)
    );
    let committed_retry_error = replay_queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(tx, &state, plan, &context)
        .expect_err("a committed claim must not be resurrected as pending");
    assert!(matches!(committed_retry_error.err, Error::InBlockchain));
    assert_eq!(replay_queue.active_len(), 1);
    assert_eq!(
        std::fs::metadata(&journal_path)
            .expect("claim journal metadata after committed retry")
            .len(),
        first_len,
        "committed retry must not append another durable Put"
    );
}

#[test]
fn strict_durable_claim_rolls_over_to_exact_current_height_and_overlapping_roster() {
    let (_dir, journal_path) = temp_plan_journal("strict-claim-current-rollover-v4.norito");
    let mut state = test_state();
    disable_nexus(&mut state, "apply disabled Nexus state");
    let validators = (0_u8..5)
        .map(|offset| {
            let keypair = iroha_crypto::KeyPair::from_seed(
                vec![0xB0_u8.saturating_add(offset); 32],
                iroha_crypto::Algorithm::Ed25519,
            );
            PeerId::new(keypair.public_key().clone())
        })
        .collect::<Vec<_>>();
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        for validator in &validators[..4] {
            topology.push(validator.clone());
        }
        topology.commit();
    }
    seed_committed_height_for_queue_test(&state, 1);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_211));
    let make_queue = || single_lane_routed_queue(&time_source);
    let queue = make_queue();
    open_plan_journal(&queue, &journal_path, true, "install rollover journal");
    let tx = accepted_tx_by_someone(&time_source);
    register_accepted_tx_authority_for_queue_test(&mut state, &tx);
    let plan = queue
        .route_plan_with_state(&tx, &state)
        .expect("resolve rollover route");
    let original_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture original rollover context");
    let original_claim = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &original_context,
        )
        .expect("persist original rollover claim");
    let original_len = fs::metadata(&journal_path)
        .expect("rollover journal metadata")
        .len();

    seed_committed_height_for_queue_test(&state, 3);
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        for validator in &validators[1..] {
            topology.push(validator.clone());
        }
        topology.commit();
    }
    let current_context = queue
        .plan_admission_context_with_state(&state, &plan)
        .expect("capture exact current rollover context");
    assert_ne!(current_context, original_context);
    assert_eq!(current_context.route_incarnations[0].validator_count, 4);
    assert_eq!(
        current_context.route_incarnations[0].durability_threshold, 2,
        "four-authority rollover requires f+1 durable copies"
    );
    assert_eq!(
        validators[..4]
            .iter()
            .filter(|validator| validators[1..].contains(validator))
            .count(),
        3,
        "fixture must model a three-of-four overlapping authority rotation"
    );
    assert!(
        queue
            .has_revalidatable_durable_plan_claim_with_state(&tx, &state, &plan, &current_context,),
        "each overlapping current authority must be able to request the exact rollover"
    );

    let current_claim = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &current_context,
        )
        .expect("exact current context must durably replace the old claim");
    assert_eq!(current_claim.context, current_context);
    assert_eq!(current_claim.routing_plan, plan);
    assert_eq!(
        current_claim.enqueue_timestamp_ms, original_claim.enqueue_timestamp_ms,
        "claim rollover must preserve FIFO ownership time"
    );
    assert_ne!(
        current_claim.journal_record_digest,
        original_claim.journal_record_digest
    );
    assert_eq!(queue.active_len(), 1);
    let rollover_len = fs::metadata(&journal_path)
        .expect("rollover journal metadata after replacement")
        .len();
    assert!(rollover_len > original_len);
    assert!(
        !queue.has_revalidatable_durable_plan_claim_with_state(
            &tx,
            &state,
            &plan,
            &original_context,
        ),
        "once rebound, the obsolete roster generation must not replace the current claim"
    );
    let exact_current_retry = queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx.clone(),
            &state,
            plan.clone(),
            &current_context,
        )
        .expect("current claim retry must be idempotent");
    assert_eq!(exact_current_retry, current_claim);
    assert_eq!(
        fs::metadata(&journal_path)
            .expect("rollover journal metadata after exact retry")
            .len(),
        rollover_len,
        "exact current retry must not append another Put"
    );
    drop(queue);

    let replay_queue = make_queue();
    assert_eq!(
        open_plan_journal(
            &replay_queue,
            &journal_path,
            true,
            "reopen rollover journal"
        ),
        1
    );
    let summary = replay_queue
        .replay_plan_journal(&state)
        .expect("replay current rollover claim");
    assert_eq!(summary.replayed, 1);
    let rebuilt = replay_queue
        .durable_plan_claims
        .get(&tx.hash())
        .expect("rebuild current rollover claim");
    assert_eq!(rebuilt.admission_context, current_context);
    assert_eq!(
        rebuilt.enqueue_timestamp_ms,
        original_claim.enqueue_timestamp_ms
    );
    drop(rebuilt);
    let restart_retry = replay_queue
        .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
            tx,
            &state,
            plan,
            &current_context,
        )
        .expect("restart current-context retry must be idempotent");
    assert_eq!(restart_retry, current_claim);
    assert_eq!(
        fs::metadata(&journal_path)
            .expect("rollover journal metadata after restart retry")
            .len(),
        rollover_len
    );
}

#[test]
fn strict_durable_claim_rollover_recovers_every_replacement_fault_boundary() {
    let cases = [
        (
            "before-append",
            QueuePlanJournalTestFault::ReplaceBeforeAppend,
            false,
            false,
        ),
        (
            "partial-write",
            QueuePlanJournalTestFault::ReplacePartialWrite,
            true,
            false,
        ),
        (
            "after-full-write",
            QueuePlanJournalTestFault::ReplaceAfterFullWrite,
            true,
            true,
        ),
        (
            "file-sync",
            QueuePlanJournalTestFault::ReplaceSync,
            true,
            true,
        ),
        (
            "parent-sync",
            QueuePlanJournalTestFault::ReplaceParentSync,
            true,
            true,
        ),
    ];

    for (label, fault, indeterminate, replacement_survives) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal_path = dir.path().join(format!("rollover-{label}.norito"));
        let mut state = test_state();
        disable_nexus(&mut state, "apply disabled Nexus state");
        install_single_validator_topology_for_queue_test(&state, 0xBC);
        seed_committed_height_for_queue_test(&state, 1);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_313));
        let make_queue = || single_lane_routed_queue(&time_source);
        let queue = make_queue();
        open_plan_journal(
            &queue,
            &journal_path,
            true,
            "install fault-boundary rollover journal",
        );
        let tx = accepted_tx_by_someone(&time_source);
        register_accepted_tx_authority_for_queue_test(&mut state, &tx);
        let plan = queue
            .route_plan_with_state(&tx, &state)
            .expect("resolve fault-boundary rollover route");
        let original_context = queue
            .plan_admission_context_with_state(&state, &plan)
            .expect("capture original fault-boundary context");
        queue
            .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
                tx.clone(),
                &state,
                plan.clone(),
                &original_context,
            )
            .expect("persist original fault-boundary claim");
        let original_claim_len = fs::metadata(&journal_path)
            .expect("fault-boundary journal baseline metadata")
            .len();

        seed_committed_height_for_queue_test(&state, 3);
        let current_context = queue
            .plan_admission_context_with_state(&state, &plan)
            .expect("capture current fault-boundary context");
        queue.inject_plan_journal_fault(fault);
        let failure = queue
            .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
                tx.clone(),
                &state,
                plan.clone(),
                &current_context,
            )
            .expect_err("injected claim replacement boundary must not acknowledge");
        assert_eq!(
            matches!(
                &failure.err,
                Error::PlanJournalDurabilityIndeterminate { .. }
            ),
            indeterminate,
            "unexpected typed rollover failure for {label}: {failure:?}"
        );
        assert_eq!(queue.active_len(), 1);
        assert_eq!(
            queue
                .durable_plan_claims
                .get(&tx.hash())
                .expect("old in-memory claim remains until durable success")
                .admission_context,
            original_context,
            "failed rollover must not speculatively publish the new claim for {label}"
        );
        if label == "before-append" {
            assert_eq!(
                fs::metadata(&journal_path)
                    .expect("pre-append rollover journal metadata")
                    .len(),
                original_claim_len,
                "pre-append rollover rejection must leave durable bytes unchanged"
            );
        }
        drop(queue);

        let replay_queue = make_queue();
        assert_eq!(
            replay_queue
                .install_plan_journal(&journal_path, 1024 * 1024, true)
                .unwrap_or_else(|error| panic!("repair rollover {label}: {error}")),
            1
        );
        replay_queue
            .replay_plan_journal(&state)
            .unwrap_or_else(|error| panic!("replay rollover {label}: {error}"));
        let recovered_context = replay_queue
            .durable_plan_claims
            .get(&tx.hash())
            .expect("recovered fault-boundary claim")
            .admission_context
            .clone();
        assert_eq!(
            recovered_context,
            if replacement_survives {
                current_context.clone()
            } else {
                original_context.clone()
            },
            "restart must select the last complete replacement for {label}"
        );
        let converged = replay_queue
            .push_with_lane_with_state_and_routing_plan_strict_durable_claim(
                tx,
                &state,
                plan,
                &current_context,
            )
            .unwrap_or_else(|error| panic!("converge rollover {label}: {error:?}"));
        assert_eq!(converged.context, current_context);
        assert_eq!(replay_queue.active_len(), 1);
        assert_eq!(
            live_plan_journal_record_count(
                &replay_queue,
                "reopened rollover journal",
                "count converged rollover record"
            ),
            1
        );
    }
}
