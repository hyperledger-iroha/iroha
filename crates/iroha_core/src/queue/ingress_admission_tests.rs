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
                    plan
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
                        admission.admit_gossip(accept_ingress_input(tx, &shared.time_source), plan)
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
