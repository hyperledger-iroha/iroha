// Ordered ingress admission under one lifecycle fence and one committed view.

/// Sign `count` distinct inputs once, so two fixtures can admit byte-identical work.
fn signed_ingress_inputs(count: usize, time_source: &TimeSource) -> Vec<SignedTransaction> {
    (0..count)
        .map(|_| {
            signed_tx_with_attachments(
                AccountId::new(ALICE_KEYPAIR.public_key().clone()),
                &ALICE_KEYPAIR,
                time_source,
                vec![sample_unregister_instruction()],
                Metadata::default(),
                None,
            )
        })
        .collect()
}

fn accept_ingress_input(
    signed: &SignedTransaction,
    time_source: &TimeSource,
) -> AcceptedTransaction<'static> {
    try_accept_signed_queue_tx(signed.clone(), time_source).expect("fixture input is accepted")
}

#[test]
fn ingress_admission_routes_and_pushes_exactly_like_separate_operations() {
    let shared = view_counting_gossip_fixture();
    let separate = view_counting_gossip_fixture();
    let signed = signed_ingress_inputs(3, &shared.time_source);
    let expected = signed
        .iter()
        .map(|tx| {
            let accepted = accept_ingress_input(tx, &separate.time_source);
            let plan = separate
                .queue
                .route_plan_with_state(&accepted, &separate.state);
            let routed = format!("{plan:?}");
            let pushed = plan.map(|plan| {
                separate
                    .queue
                    .push_with_lane_with_state_and_routing_plan(accepted, &separate.state, plan)
                    .map_err(|failure| failure.err)
            });
            format!("{routed} {pushed:?}")
        })
        .collect::<Vec<_>>();
    let observed = shared
        .queue
        .with_ingress_admission(&shared.state, signed.len() * 2, |admission| {
            signed
                .iter()
                .map(|tx| {
                    let accepted = accept_ingress_input(tx, &shared.time_source);
                    let plan = admission.route_plan(&accepted);
                    let routed = format!("{plan:?}");
                    let pushed = plan.map(|plan| {
                        admission
                            .push(accepted, plan)
                            .map_err(|failure| failure.err)
                    });
                    format!("{routed} {pushed:?}")
                })
                .collect::<Vec<_>>()
        })
        .expect("ingress admission starts");
    assert_eq!(observed, expected);
    assert_eq!(shared.queue.queued_len(), separate.queue.queued_len());
    assert_eq!(
        shared.view_calls.load(Ordering::Relaxed),
        separate.view_calls.load(Ordering::Relaxed),
        "every routing decision and push revalidation still runs"
    );
    for tx in &signed {
        let hash = TransactionEntrypoint::External(tx.clone()).hash();
        assert!(shared.queue.contains_entrypoint_hash(hash));
        assert_eq!(
            shared.queue.routing_plan_hint(&hash),
            separate.queue.routing_plan_hint(&hash)
        );
    }
    let order = |queue: &Queue| {
        let mut index = queue.pending_order.lock();
        let mut slots = vec![0; index.len()];
        let window = index.gossip_window(&mut slots);
        assert_eq!(window.len(), index.len(), "each admission is due once");
        let hashes = window
            .iter()
            .map(|&id| index.pop_gossip(id).expect("sampled gossip head"))
            .collect::<Vec<_>>();
        assert_eq!(index.gossip_len(), 0);
        hashes
    };
    assert_eq!(order(&shared.queue), order(&separate.queue));
}

#[test]
fn ingress_admission_separates_live_replays_and_changed_membership_but_observes_expiry() {
    let state = State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let (clock, time) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(1),
            ..config_factory()
        },
        &time,
    );
    let first = accepted_tx_by_someone(&time);
    clock.advance(Duration::from_millis(5));
    let second = accepted_tx_by_someone(&time);
    assert_ne!(first.hash_as_entrypoint(), second.hash_as_entrypoint());
    queue
        .with_ingress_admission(&state, 0, |admission| {
            assert!(!admission.requires_separate_replay_check(&first));
            state
                .transactions
                .record_committed_entrypoint_membership_for_tests(
                    [first.hash_as_entrypoint()],
                    std::num::NonZeroUsize::MIN,
                );
            assert!(admission.requires_separate_replay_check(&first));
            assert!(admission.requires_separate_replay_check(&second));
        })
        .expect("a changed membership invalidates the shared negative observation");
    queue
        .with_ingress_admission(&state, 0, |admission| {
            assert!(admission.requires_separate_replay_check(&first));
            assert!(!admission.requires_separate_replay_check(&second));
            clock.advance(Duration::from_secs(2));
            assert!(!admission.requires_separate_replay_check(&first));
        })
        .expect("only an unexpired hit needs a separate check in a current admission");
    assert_eq!(queue.queued_len(), 0);
}

#[test]
fn ingress_admission_observes_its_own_earlier_pushes() {
    let fixture = view_counting_gossip_fixture();
    let signed = signed_ingress_inputs(1, &fixture.time_source).remove(0);
    let first = accept_ingress_input(&signed, &fixture.time_source);
    let retry = accept_ingress_input(&signed, &fixture.time_source);
    fixture
        .queue
        .with_ingress_admission(&fixture.state, 3, |admission| {
            assert!(!admission.contains_exact_pending_input(&first));
            let plan = admission.route_plan(&first).expect("fixture input routes");
            admission
                .push(first, plan.clone())
                .expect("fresh input is admitted");
            assert!(
                admission.contains_exact_pending_input(&retry),
                "a later entry observes the custody an earlier entry created"
            );
            let duplicate = admission
                .push(retry, plan)
                .expect_err("an exact duplicate is not admitted twice");
            assert!(matches!(duplicate.err, Error::IsInQueue), "{duplicate:?}");
        })
        .expect("ingress admission starts");
    assert!(fixture.queue.contains_exact_pending_input(
        &accept_ingress_input(&signed, &fixture.time_source),
        &fixture.state
    ));
    assert_eq!(fixture.queue.queued_len(), 1);
}

#[test]
fn ingress_admission_manifest_projection_tracks_route_and_exact_registry_owner() {
    let fixture = view_counting_gossip_fixture();
    let queue = &fixture.queue;
    let view = fixture.state.view();
    let mut access = EagerAdmissionStateAccess::new(&view, 1, 0);
    let lane = LaneId::SINGLE;
    let space = DataSpaceId::UNIVERSAL;
    let read = |access: &mut EagerAdmissionStateAccess<'_, '_>| {
        let eligible = access.manifest_authority_eligible_lanes(lane, space);
        assert!(eligible.contains(&lane));
        queue.lane_manifest_admission_snapshot(lane, space, eligible)
    };
    let (original, first, _) = read(&mut access).unwrap();
    let first = first.unwrap();
    let (_, again, _) = read(&mut access).unwrap();
    assert!(Arc::ptr_eq(&first, &again.unwrap()));
    assert!(
        !access
            .manifest_authority_eligible_lanes(lane, DataSpaceId::new(99))
            .contains(&lane)
    );
    assert!(
        !access
            .manifest_authority_eligible_lanes(LaneId::new(99), space)
            .contains(&lane)
    );
    let (_, revisited, _) = read(&mut access).unwrap();
    assert!(!Arc::ptr_eq(&first, &revisited.unwrap()));
    let budget = fixture.state.ivm_execution_budget();
    queue
        .install_lane_manifests_for_testing(&Arc::new(LaneManifestRegistry::default()), &budget)
        .unwrap();
    assert!(read(&mut access).is_err());
    let mut replacement = original.status(lane).unwrap().clone();
    replacement.alias = "reloaded".to_owned();
    let owner = Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([(
        lane,
        replacement,
    )])));
    queue
        .install_lane_manifests_for_testing(&owner, &budget)
        .unwrap();
    let (observed, status, _) = read(&mut access).unwrap();
    assert!(Arc::ptr_eq(&owner, &observed));
    assert_eq!(status.unwrap().alias, "reloaded");
}

#[test]
fn ingress_admission_manifest_reload_between_pushes_refuses_the_next_input() {
    let fixture = view_counting_gossip_fixture();
    let queue = &fixture.queue;
    let signed = signed_ingress_inputs(2, &fixture.time_source);
    let original = queue.lane_manifests.read().clone();
    let budget = fixture.state.ivm_execution_budget();
    let second = || accept_ingress_input(&signed[1], &fixture.time_source);
    queue
        .with_ingress_admission(&fixture.state, 3, |admission| {
            admission
                .push(
                    accept_ingress_input(&signed[0], &fixture.time_source),
                    single_default_plan(),
                )
                .unwrap();
            queue
                .install_lane_manifests_for_testing(
                    &Arc::new(LaneManifestRegistry::default()),
                    &budget,
                )
                .unwrap();
            let failure = admission.push(second(), single_default_plan()).unwrap_err();
            assert!(matches!(failure.err, Error::Governance(_)));
            assert_eq!(queue.queued_len(), 1);
            queue
                .install_lane_manifests_for_testing(&original, &budget)
                .unwrap();
            admission.push(second(), single_default_plan()).unwrap();
        })
        .unwrap();
    assert_eq!(queue.queued_len(), 2);
}

#[test]
fn ingress_admission_resolves_each_route_authority_once_against_its_view() {
    let fixture = view_counting_gossip_fixture();
    let route = crate::state::LaneAuthorityRoute::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    let expected = fixture.state.resolve_route_authority(route);
    assert_eq!(
        State::resolve_route_authority_in_view(&fixture.state.view(), route),
        expected
    );
    fixture
        .queue
        .with_ingress_admission(&fixture.state, 0, |admission| {
            assert_eq!(admission.route_authority(route).cloned(), expected);
            let first = admission
                .route_authority(route)
                .map(|committee| std::ptr::from_ref(committee));
            let second = admission
                .route_authority(route)
                .map(|committee| std::ptr::from_ref(committee));
            assert_eq!(first, second, "the admission reuses its resolved committee");
        })
        .expect("ingress admission starts");
}

#[test]
#[should_panic(expected = "ingress admission performs at most its declared operations")]
fn ingress_admission_refuses_more_operations_than_declared() {
    let fixture = view_counting_gossip_fixture();
    let tx = accepted_tx_by_someone(&fixture.time_source);
    let _ = fixture
        .queue
        .with_ingress_admission(&fixture.state, 0, |admission| admission.route_plan(&tx));
}

#[test]
fn ingress_gossip_frame_measurement_cannot_replace_another_input() {
    let fixture = view_counting_gossip_fixture();
    let signed = signed_ingress_inputs(2, &fixture.time_source);
    let first = accept_ingress_input(&signed[0], &fixture.time_source);
    let second = accept_ingress_input(&signed[1], &fixture.time_source);
    let first_frame = first.entrypoint_bytes();
    let second_frame = second.entrypoint_bytes();
    let original = crate::gossiper::GossipFrame::measure(&first_frame);
    let first_hash = first.hash_as_entrypoint();
    let second_hash = second.hash_as_entrypoint();
    assert_ne!(first_hash, second_hash);
    let plan = single_default_plan();
    fixture
        .queue
        .with_ingress_admission(&fixture.state, 4, |admission| {
            for tx in [first, second] {
                // Intentionally offer the previous frame again on the second admission.
                assert!(matches!(
                    admission.admit_gossip(tx, &plan, Some(&original)),
                    GossipAdmission::Pushed(Ok(_))
                ));
            }
        })
        .expect("shared ingress admission");
    for (frame, hash) in [(first_frame, first_hash), (second_frame, second_hash)] {
        assert_eq!(
            fixture
                .queue
                .resident_hash_for_frame(&iroha_crypto::Hash::new(frame.as_slice())),
            Some(hash)
        );
    }
}

#[test]
fn ingress_gossip_admission_matches_separate_gossip_admission() {
    let shared = view_counting_gossip_fixture();
    let separate = view_counting_gossip_fixture();
    let signed = signed_ingress_inputs(3, &shared.time_source);
    let mismatch = RoutingPlan::single(RoutingDecision::new(LaneId::new(9), DataSpaceId::new(9)));
    let plans = [
        single_default_plan(),
        mismatch.clone(),
        single_default_plan(),
    ];
    let expected = signed
        .iter()
        .zip(&plans)
        .map(|(tx, plan)| {
            format!(
                "{:?}",
                separate.queue.admit_gossip_with_state(
                    accept_ingress_input(tx, &separate.time_source),
                    &separate.state,
                    plan,
                    SubmissionOrigin::Unattributed,
                )
            )
        })
        .collect::<Vec<_>>();
    let (observed, enqueued) = shared
        .queue
        .with_unpublished_ingress_admission(&shared.state, signed.len() * 2, |admission| {
            signed
                .iter()
                .zip(&plans)
                .map(|(tx, plan)| {
                    format!(
                        "{:?}",
                        admission.admit_gossip(
                            accept_ingress_input(tx, &shared.time_source),
                            plan,
                            None
                        )
                    )
                })
                .collect::<Vec<_>>()
        })
        .expect("ingress admission starts");
    assert_eq!(observed, expected);
    assert!(enqueued);
    assert_eq!(shared.queue.queued_len(), 2);
    assert_eq!(shared.queue.queued_len(), separate.queue.queued_len());
    assert_eq!(
        shared.view_calls.load(Ordering::Relaxed),
        separate.view_calls.load(Ordering::Relaxed),
        "each input is routed once and its view-derived plan is pushed without rederivation"
    );

    let refused = signed_ingress_inputs(1, &shared.time_source).remove(0);
    let (outcome, enqueued) = shared
        .queue
        .with_unpublished_ingress_admission(&shared.state, 2, |admission| {
            admission.admit_gossip(
                accept_ingress_input(&refused, &shared.time_source),
                &mismatch,
                None,
            )
        })
        .expect("ingress admission starts");
    assert!(
        matches!(&outcome, GossipAdmission::PlanMismatch(local) if *local == single_default_plan()),
        "{outcome:?}"
    );
    assert!(!enqueued, "an admission that enqueued nothing reports so");
}

#[test]
fn bounded_selection_releases_the_mutation_fence_between_candidate_chunks() {
    let state = State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        Config {
            capacity: 1024.try_into().unwrap(),
            ..config_factory()
        },
        &time_source,
    ));
    let window = SELECTION_FENCE_CHUNK + 1;
    let mut hashes = Vec::with_capacity(window);
    for _ in 0..window {
        let tx = accepted_tx_by_someone(&time_source);
        hashes.push(tx.hash_as_entrypoint());
        queue
            .push(tx, state.view())
            .expect("fixture input is admitted");
    }
    let late = accepted_tx_by_someone(&time_source);
    let late_hash = late.hash_as_entrypoint();
    let (released_tx, released_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    *queue.selection_fence_handoff.lock() = Some((released_tx, resume_rx));
    let selected = std::thread::scope(|scope| {
        let selection = scope.spawn(|| {
            queue.bounded_pending_snapshot(
                &state.view(),
                NonZeroUsize::new(window).expect("nonzero window"),
            )
        });
        released_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the selector releases the fence after one chunk");
        queue
            .push(late, state.view())
            .expect("admission does not wait for the whole selection window");
        resume_tx
            .send(())
            .expect("selector waits for the handoff reply");
        selection.join().expect("selector thread")
    })
    .expect("selection stays healthy");
    assert_eq!(
        selected
            .iter()
            .map(AcceptedTransaction::hash_as_entrypoint)
            .collect::<Vec<_>>(),
        hashes,
        "every candidate of the window is still checked in FIFO order"
    );
    assert!(queue.contains_entrypoint_hash(late_hash));
    assert_eq!(queue.active_len(), window + 1);
}

#[test]
fn selection_and_leases_skip_committed_carriers_of_every_fence_chunk() {
    let state = State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let (_clock, time) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        Config {
            capacity: 1024.try_into().unwrap(),
            ..config_factory()
        },
        &time,
    ));
    let window = SELECTION_FENCE_CHUNK + 3;
    let mut hashes = Vec::with_capacity(window);
    for _ in 0..window {
        let tx = accepted_tx_by_someone(&time);
        hashes.push(tx.hash_as_entrypoint());
        queue.push(tx, state.view()).unwrap();
    }
    let scan = NonZeroUsize::new(window).unwrap();
    let select = |view: &StateView<'_>| queue.bounded_pending_inputs(view, scan).unwrap();
    let budget = state.ivm_execution_budget();
    let capture = |view: &StateView<'_>, inputs: &[QueuedTransaction]| {
        let selection = queue
            .begin_pending_payload_selection(&state, state.state_view_generation())
            .unwrap();
        queue
            .capture_pending_payload_lease(&state, selection, view, inputs, &budget)
            .unwrap()
    };
    let before = state.view();
    let all = select(&before);
    assert_eq!(all.len(), window);
    let lease = capture(&before, &all).expect("nothing is committed yet");

    // Publish only the membership. World, its generation and the queue stay the same.
    let committed = [
        0,
        7,
        SELECTION_FENCE_CHUNK - 1,
        SELECTION_FENCE_CHUNK,
        window - 1,
    ];
    let mut membership = state.transactions.block();
    membership.insert_block(
        committed.iter().map(|index| hashes[*index]).collect(),
        nonzero!(1_usize),
    );
    membership.commit().expect("commit some carriers");
    let after = state.view();

    let left: Vec<_> = (0..window)
        .filter(|index| !committed.contains(index))
        .map(|index| hashes[index])
        .collect();
    let selected = select(&after);
    assert_eq!(
        selected
            .iter()
            .map(|tx| tx.hash_as_entrypoint())
            .collect::<Vec<_>>(),
        left
    );
    assert_eq!(select(&before).len(), window, "an older view keeps its cut");
    assert!(capture(&after, &all).is_none());
    assert!(capture(&after, &selected).is_some());
    for (index, input) in all.iter().enumerate() {
        assert_eq!(
            capture(&after, std::slice::from_ref(input)).is_none(),
            committed.contains(&index)
        );
    }
    assert!(queue.pending_payload_lease_is_current(&state, &before, &lease));
    assert!(!queue.pending_payload_lease_is_current(&state, &after, &lease));
    let lease = capture(&after, &selected).unwrap();
    assert!(queue.pending_payload_lease_is_current(&state, &after, &lease));
}

#[test]
fn lane_page_cannot_adopt_same_hash_readmitted_between_fence_chunks() {
    let state = State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let (_clock, time) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test(
        Config {
            capacity: 1024.try_into().unwrap(),
            ..config_factory()
        },
        &time,
    );
    for _ in 0..SELECTION_FENCE_CHUNK {
        queue
            .push(accepted_tx_by_someone(&time), state.view())
            .unwrap();
    }
    let last = accepted_tx_by_someone(&time);
    let hash = last.hash_as_entrypoint();
    queue.push(last.clone(), state.view()).unwrap();
    let limit = NonZeroUsize::new(SELECTION_FENCE_CHUNK + 1).unwrap();
    let (released, handoff) = mpsc::sync_channel(1);
    let (resume, blocked) = mpsc::sync_channel(1);
    *queue.selection_fence_handoff.lock() = Some((released, blocked));
    let (selection, continuation) = std::thread::scope(|scope| {
        let page = scope.spawn(|| {
            queue.bounded_lane_inputs(&state.view(), limit, PendingLaneCursor::default())
        });
        handoff.recv_timeout(Duration::from_secs(60)).unwrap();
        queue.clear_all();
        queue.push(last, state.view()).unwrap();
        resume.send(()).unwrap();
        page.join().unwrap().unwrap()
    });
    assert!(continuation.is_none());
    assert_eq!(selection.len(), SELECTION_FENCE_CHUNK);
    assert!(
        selection
            .iter()
            .all(|tx| tx.as_accepted().hash_as_entrypoint() != hash)
    );
    let (fresh, _) = queue
        .bounded_lane_inputs(&state.view(), limit, PendingLaneCursor::default())
        .unwrap();
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].as_accepted().hash_as_entrypoint(), hash);
}

#[test]
fn gossip_dispatch_checks_expiry_while_the_original_admission_is_still_charged() {
    let state = State::new(
        world_with_test_domains(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let (clock, time) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(1),
            expired_cull_interval: Duration::from_secs(10),
            ..config_factory()
        },
        &time,
    );
    let generation = state.state_view_generation();
    queue
        .push(accepted_tx_by_someone(&time), state.view())
        .unwrap();
    let sample = queue.gossip_batch_with_state(1, &state);
    let first = (sample[0].hash, sample[0].incarnation);
    clock.advance(Duration::from_millis(500));
    queue
        .push(accepted_tx_by_someone(&time), state.view())
        .unwrap();
    let sample = queue.gossip_batch_with_state(1, &state);
    let second = (sample[0].hash, sample[0].incarnation);
    let charged = queue.retained_bytes();
    assert!(charged > 0);
    assert!(queue.gossip_dispatch_current(&state, generation, &[first, second]));
    clock.advance(Duration::from_millis(501));
    assert!(!queue.gossip_dispatch_current(&state, generation, &[second, first]));
    assert!(queue.gossip_dispatch_current(&state, generation, &[second]));
    assert_eq!(queue.queued_len(), 2);
    assert_eq!(queue.retained_bytes(), charged);
}
