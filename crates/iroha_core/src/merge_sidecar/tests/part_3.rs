#[test]
fn legacy_lifecycle_v1_snapshot_is_rejected_without_migration() {
    let temp = tempfile::tempdir().expect("temporary lifecycle root");
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    let limits = MergeSidecarLimits::defaults();
    let mut server = durable_transport(temp.path(), limits);
    server
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("admit one current request");
    server.cancel_unmaterialized_server_request(&requester, &request);
    let current = lifecycle_snapshot(&server).payload;
    let legacy = UnsupportedMergeSidecarLifecycleSnapshotV1::new(
        UnsupportedMergeSidecarLifecyclePayloadV1 {
            version: 1,
            geometry: current.geometry.runtime,
            next_stream_epoch: current.next_stream_epoch,
            server_service_generation: current.server_service_generation,
            request_streams: current.request_streams,
            server_streams: current.server_streams,
            server_request_gates: current.server_request_gates,
        },
    );
    let legacy_bytes = norito::to_bytes(&legacy).expect("encode legacy V1 fixture");
    let journal = server
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns lifecycle journal");
    let state_path = journal.state_path();
    let journal_directory = journal.directory.clone();
    {
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&state_path)
            .expect("open current lifecycle state for retired-format mutation");
        file.write_all(&legacy_bytes)
            .expect("write legacy lifecycle bytes");
        file.sync_all().expect("sync legacy lifecycle bytes");
    }
    MergeSidecarLifecycleJournal::sync_directory(&journal_directory)
        .expect("sync retired lifecycle mutation");
    drop(server);

    assert_durable_lifecycle_error(temp.path(), limits, "migration is not supported");
}

#[test]
fn legacy_lifecycle_v2_snapshot_is_rejected_without_layout_guessing() {
    let temp = tempfile::tempdir().expect("temporary lifecycle root");
    let limits = MergeSidecarLimits::defaults();
    let server = durable_transport(temp.path(), limits);
    let current = lifecycle_snapshot(&server).payload;
    let legacy = UnsupportedMergeSidecarLifecycleSnapshotV2::new(
        UnsupportedMergeSidecarLifecyclePayloadV2 {
            version: 2,
            geometry: current.geometry,
            next_stream_epoch: current.next_stream_epoch,
            server_service_generation: current.server_service_generation,
            materialization_requester_cursor: current.materialization_requester_cursor,
            request_streams: current.request_streams,
            server_streams: current.server_streams,
            server_request_gates: current.server_request_gates,
        },
    );
    let legacy_bytes = norito::to_bytes(&legacy).expect("encode legacy V2 fixture");
    let journal = server
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns lifecycle journal");
    fs::write(journal.state_path(), legacy_bytes).expect("install legacy V2 lifecycle bytes");
    MergeSidecarLifecycleJournal::sync_directory(&journal.directory)
        .expect("sync retired V2 lifecycle mutation");
    drop(server);

    assert_durable_lifecycle_error(temp.path(), limits, "migration is not supported");
}

#[test]
fn transient_response_capacity_defers_materialization_on_the_same_delivery() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let hub = peer(b"capacity retry hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub.clone());
    let mut server = MergeSidecarTransport::new();

    for index in 0..MAX_OUTBOUND_SESSIONS_PER_SOURCE {
        let requester = peer(format!("capacity retry filler {index}").as_bytes());
        let request = routed_server_request(
            &base,
            requester.clone(),
            format!("capacity retry filler request {index}").as_bytes(),
            1,
        );
        let route = routes.mint_via(requester.clone(), hub.clone());
        admit_materialize(&mut server, &request, Some(&route), now);
        enqueue_test_response(&mut server, request, Some(route), vec![0x31], now);
    }

    let requester = peer(b"capacity retry requester");
    let request = routed_server_request(&base, requester.clone(), b"capacity retry request", 1);
    let route = routes.mint_via(requester.clone(), hub);
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route), &local_peer, now,)
            .expect("retain retryable work while the exact source budget is full"),
        ServerRequestAdmission::Existing
    ));
    let source = ServerRequestSource::Authenticated(route.source_key());
    let key = (requester.clone(), request.request_id);
    assert!(
        server.server_request_gates[&key].attempts[&source].materialization_retryable,
        "transient capacity pressure must not require a reconnect"
    );

    let released = server.drain_outbound_chunks(1, now);
    assert_eq!(released.len(), 1);
    assert!(acknowledge_reply_chunk(&mut server, &released[0], now));
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(&mut server, request, Some(route), vec![0x42], now);
}

#[test]
fn terminal_retirement_releases_multi_source_quota_for_honest_admission() {
    let (_, requester, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let hubs = [
        peer(b"terminal retirement attack hub a"),
        peer(b"terminal retirement attack hub b"),
        peer(b"terminal retirement attack hub c"),
    ];
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(
        hubs[0].clone(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
    );
    let mut limits = MergeSidecarLimits::defaults();
    limits.inbound_sessions_per_peer = MAX_SERVER_REQUEST_GATES_PER_SOURCE + 1;
    let mut server = MergeSidecarTransport::with_limits(DEFAULT_REPLY_SOURCE_CAPACITY, limits)
        .expect("gate-quota fixture has a distinct semantic forward window");
    let mut attack_requests = Vec::new();

    for sequence in 1..=MAX_SERVER_REQUEST_GATES_PER_SOURCE {
        let mut request = base.clone();
        request.semantic_sequence =
            semantic_sequence(u64::try_from(sequence).expect("bounded gate count fits u64"));
        request.closed_through = 0;
        request.bind_canonical_request_id();
        for hub in &hubs {
            let route = routes.mint_via(requester.clone(), hub.clone());
            server
                .admit_server_request(&requester, &request, Some(&route), &local_peer, now)
                .expect("attach every attack gate to every authenticated source");
        }
        attack_requests.push(request);
    }

    for hub in &hubs {
        assert_eq!(
            server.source_gate_count(&ServerRequestSource::RecoveredAuthenticated(hub.clone())),
            MAX_SERVER_REQUEST_GATES_PER_SOURCE,
            "one requester filled this source's entire gate quota"
        );
    }
    let mut honest = base.clone();
    honest.semantic_sequence = semantic_sequence(
        u64::try_from(MAX_SERVER_REQUEST_GATES_PER_SOURCE + 1).expect("bounded sequence"),
    );
    honest.closed_through = 0;
    honest.bind_canonical_request_id();
    let honest_route = routes.mint_via(requester.clone(), hubs[0].clone());
    assert!(matches!(
        server.admit_server_request(&requester, &honest, Some(&honest_route), &local_peer, now,),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));

    for remaining in (0..MAX_SERVER_REQUEST_GATES_PER_SOURCE).rev() {
        let request = attack_requests
            .pop()
            .expect("retire the highest retained semantic occurrence");
        server
            .retire_unmaterialized_server_request(&requester, &request)
            .expect("terminal retirement durably releases every attached source");
        assert_eq!(
            server.server_streams[&requester].highest_sequence,
            u64::try_from(remaining).expect("bounded remaining count fits u64")
        );
        for hub in &hubs {
            assert_eq!(
                server.source_gate_count(&ServerRequestSource::RecoveredAuthenticated(hub.clone())),
                remaining
            );
        }
    }
    assert!(server.server_request_gates.is_empty());
    admit_materialize(&mut server, &honest, Some(&honest_route), now);
}

#[test]
fn durable_terminal_retirement_is_not_restored_and_exact_replay_is_fresh() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, requester, _, request, now) = start_session(1, 3);
    let key = (requester.clone(), request.request_id);
    let mut server = default_durable_transport(temp.path());
    admit_materialize(&mut server, &request, None, now);
    persist_lifecycle(&mut server);
    server
        .retire_unmaterialized_server_request(&requester, &request)
        .expect("persist terminal gate retirement");
    assert!(!server.server_request_gates.contains_key(&key));
    assert_eq!(server.server_streams[&requester].highest_sequence, 0);
    drop(server);

    let mut restarted = default_durable_transport(temp.path());
    assert!(!restarted.server_request_gates.contains_key(&key));
    assert_eq!(restarted.server_streams[&requester].highest_sequence, 0);
    admit_materialize(&mut restarted, &request, None, now);
    enqueue_test_response(&mut restarted, request, None, vec![0x42], now);
}

#[test]
fn failed_terminal_retirement_persist_leaves_memory_unchanged() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, requester, _, request, now) = start_session(1, 3);
    let key = (requester.clone(), request.request_id);
    let mut server = default_durable_transport(temp.path());
    admit_materialize(&mut server, &request, None, now);
    persist_lifecycle(&mut server);
    let before = lifecycle_snapshot(&server);
    server.obstruct_lifecycle_journal_temp_for_test();

    assert!(matches!(
        server.retire_unmaterialized_server_request(&requester, &request),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("unsafe lifecycle journal temp artifact")
    ));
    assert_eq!(lifecycle_snapshot(&server), before);
    assert!(
        server.server_request_gates[&key]
            .attempts
            .values()
            .all(|attempt| attempt.materialization_authorized),
        "failed persistence must leave the exact live admission untouched"
    );
}

#[test]
fn response_materialization_requires_and_consumes_its_exact_admission_gate() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"materialization gate hub"));
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    assert!(matches!(
        server.enqueue_response(request.clone(), Some(route.clone()), vec![0x11], now),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));

    admit_materialize(&mut server, &request, Some(&route), now);
    let mut changed = request.clone();
    changed.reference_digest = Hash::new(b"changed after admission");
    assert!(matches!(
        server.enqueue_response(changed, Some(route.clone()), vec![0x11], now),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));

    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route.clone()),
        vec![0x11],
        now,
    );
    let post = drain_one(&mut server, now);
    assert!(acknowledge_reply_chunk(&mut server, &post, now));
    assert!(server.outbound.is_empty());
    assert!(matches!(
        server.enqueue_response(request.clone(), Some(route), vec![0x11], now),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    server.cancel_unmaterialized_server_request(&requester, &request);
    assert_eq!(
        server.server_request_gates.len(),
        1,
        "a consumed gate remains bounded semantic-delivery history"
    );
}

#[test]
fn inactive_reply_route_is_rejected_before_server_gate_admission() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(requester.clone());
    let route = routes.mint(requester.clone());
    assert!(routes.retire(&route));
    let mut server = MergeSidecarTransport::new();

    assert!(matches!(
        server.admit_server_request(&requester, &request, Some(&route), &local_peer, now,),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    assert!(server.server_request_gates.is_empty());
    assert!(server.outbound.is_empty());
}

#[test]
fn route_retirement_between_admission_and_enqueue_releases_all_response_reservations() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let hub_a = peer(b"retired materialization hub a");
    let hub_b = peer(b"retired materialization hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let source_b = ServerRequestSource::Authenticated(route_b.source_key());
    let mut server = MergeSidecarTransport::new();

    admit_materialize(&mut server, &request, Some(&route_a), now);
    assert!(routes.retire(&route_a));
    assert!(matches!(
        server.enqueue_response(request.clone(), Some(route_a), vec![0x91], now,),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    let parked_attempt = server
        .server_request_gates
        .values()
        .next()
        .and_then(|gate| gate.attempts.get(&source_a))
        .expect("retired source keeps bounded route and cursor history");
    assert!(!parked_attempt.materialization_authorized);
    assert!(parked_attempt.authorized_materialization_route.is_none());
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    assert_eq!(server.outbound_attempt_count(), 0);
    assert_eq!(server.global_outbound_bytes(), 0);
    assert_eq!(server.source_outbound_count(&source_a), 0);
    assert_eq!(server.source_outbound_bytes(&source_a), 0);

    admit_materialize(&mut server, &request, Some(&route_b), now);
    enqueue_test_response(&mut server, request, Some(route_b.clone()), vec![0x92], now);
    assert_eq!(server.source_outbound_count(&source_b), 1);
    assert_eq!(server.source_outbound_bytes(&source_b), 1);
    let post = drain_one(&mut server, now);
    assert!(matches!(
        &post,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&route_b)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.bytes.as_slice() == [0x92])
    ));
    assert!(acknowledge_reply_chunk(&mut server, &post, now));
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    assert_eq!(server.outbound_attempt_count(), 0);
    assert_eq!(server.global_outbound_bytes(), 0);
    assert_eq!(server.source_outbound_count(&source_b), 0);
    assert_eq!(server.source_outbound_bytes(&source_b), 0);
}

#[test]
fn completed_source_later_and_reconnect_stay_terminal_while_sibling_progresses() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let mut server = MergeSidecarTransport::new();
    let hub_a = peer(b"completed terminal source hub a");
    let hub_b = peer(b"completed terminal source hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let prior_route = routes.mint_via(requester.clone(), hub_a.clone());
    let sibling_route = routes.mint_via(requester.clone(), hub_b);
    let source_a = ServerRequestSource::Authenticated(prior_route.source_key());
    let source_b = ServerRequestSource::Authenticated(sibling_route.source_key());
    admit_materialize(&mut server, &request, Some(&prior_route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(prior_route.clone()),
        vec![0x11],
        now,
    );
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&sibling_route), &local_peer, now,)
            .expect("attach an independent sibling to the materialized response"),
        ServerRequestAdmission::Existing
    ));
    let first = server.drain_outbound_chunks(1, now);
    assert!(matches!(
        first.as_slice(),
        [MergeSidecarPost {
            reply_route: Some(route),
            ..
        }] if route.same_delivery(&prior_route)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &first[0], now));
    let key = (requester.clone(), request.request_id);
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Complete
    );
    assert!(!server.outbound[&key].attempts.contains_key(&source_a));
    assert!(server.outbound[&key].attempts.contains_key(&source_b));
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&prior_route), &local_peer, now,)
            .expect("an exact completed-source duplicate remains terminal"),
        ServerRequestAdmission::Existing
    ));
    assert!(!server.outbound[&key].attempts.contains_key(&source_a));

    let later_route = routes
        .redeliver(&prior_route)
        .expect("mint later delivery for the same source");
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&later_route), &local_peer, now,)
            .expect("later delivery preserves the terminal cursor"),
        ServerRequestAdmission::Existing
    ));
    assert!(!server.outbound[&key].attempts.contains_key(&source_a));
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Complete
    );
    assert!(routes.retire(&later_route));
    let reconnected_route = routes.mint_via(requester.clone(), hub_a.clone());
    assert!(matches!(
        server
            .admit_server_request(
                &requester,
                &request,
                Some(&reconnected_route),
                &local_peer,
                now,
            )
            .expect("reconnect preserves the completed source cursor"),
        ServerRequestAdmission::Existing
    ));
    assert!(!server.outbound[&key].attempts.contains_key(&source_a));
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Complete
    );

    let sibling_only = server.drain_outbound_chunks(usize::MAX, now);
    assert!(matches!(
        sibling_only.as_slice(),
        [MergeSidecarPost {
            reply_route: Some(sibling),
            message,
            ..
        }] if sibling.same_delivery(&sibling_route)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.chunk_index == 0)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &sibling_only[0], now));
    assert!(server.outbound.is_empty());

    assert!(routes.retire(&reconnected_route));
    let rematerialized_route = routes.mint_via(requester.clone(), hub_a);
    assert!(matches!(
        server
            .admit_server_request(
                &requester,
                &request,
                Some(&rematerialized_route),
                &local_peer,
                now,
            )
            .expect("completed reconnect without shared bytes remains terminal"),
        ServerRequestAdmission::Existing
    ));
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Complete
    );
    assert!(server.drain_outbound_chunks(usize::MAX, now).is_empty());
    assert!(server.outbound.is_empty());
}

#[test]
fn exact_delivery_retry_stays_terminal_beyond_retired_ttl_horizon() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(requester.clone());
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route.clone()),
        vec![0x11],
        now,
    );
    let first = server.drain_outbound_chunks(usize::MAX, now);
    assert_eq!(first.len(), 1);
    let first_admission = reply_chunk_admission(&first[0]);
    let stale_first_admission = first_admission.clone();
    assert!(
        server
            .acknowledge_outbound_chunk(&first_admission, now)
            .expect("the first exact writer receipt advances")
    );

    let retry_at = now + Duration::from_secs(301);
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route), &local_peer, retry_at,)
            .expect("elapsed time cannot reopen a completed semantic request"),
        ServerRequestAdmission::Existing
    ));
    assert!(
        server
            .drain_outbound_chunks(usize::MAX, retry_at)
            .is_empty()
    );
    assert!(
        !server
            .acknowledge_outbound_chunk(&stale_first_admission, retry_at)
            .expect("a consumed old receipt is a harmless no-op"),
        "a cloned receipt cannot reopen or advance the terminal source"
    );
}

#[test]
fn completed_source_does_not_block_a_new_alternate_source() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let hub_a = peer(b"completed source hub a");
    let hub_b = peer(b"completed source hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(&mut server, request.clone(), Some(route_a), vec![0x11], now);
    let first = server.drain_outbound_chunks(usize::MAX, now);
    assert_eq!(first.len(), 1);
    assert!(acknowledge_reply_chunk(&mut server, &first[0], now));

    admit_materialize(&mut server, &request, Some(&route_b), now);
    enqueue_test_response(&mut server, request, Some(route_b.clone()), vec![0x11], now);
    let alternate = server.drain_outbound_chunks(usize::MAX, now);
    assert!(matches!(
        alternate.as_slice(),
        [MergeSidecarPost {
            reply_route: Some(route),
            ..
        }] if route.same_delivery(&route_b)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &alternate[0], now));
}

#[test]
fn configured_route_source_capacity_bounds_semantic_attempts() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let hub_a = peer(b"configured source capacity hub a");
    let hub_b = peer(b"configured source capacity hub b");
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), 1);
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let mut server =
        MergeSidecarTransport::with_reply_source_capacity(1).expect("one-source response geometry");
    admit_materialize(&mut server, &request, Some(&route_a), now);
    assert!(matches!(
        server.admit_server_request(&requester, &request, Some(&route_b), &local_peer, now),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));
}

#[test]
fn authenticated_source_limits_are_fixed_at_four_gates_two_sessions_and_sixteen_mibibytes() {
    assert_eq!(MAX_SERVER_REQUEST_GATES_PER_SOURCE, 4);
    assert_eq!(MAX_OUTBOUND_SESSIONS_PER_SOURCE, 2);
    assert_eq!(MAX_OUTBOUND_BYTES_PER_SOURCE, 16 * 1024 * 1024);
}

#[test]
fn configured_source_geometry_reserves_more_than_eight_independent_attempts() {
    assert!(matches!(
        MergeSidecarTransport::with_reply_source_capacity(usize::MAX),
        Err(MergeSidecarError::Capacity(
            "outbound response session geometry"
        ))
    ));

    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let source_capacity = 9;
    let first_hub = peer(b"configured geometry hub 0");
    let mut routes =
        NetworkReplyRouteTestFixture::with_source_capacity(first_hub.clone(), source_capacity);
    let first_route = routes.mint_via(requester.clone(), first_hub);
    let mut server = MergeSidecarTransport::with_reply_source_capacity(source_capacity)
        .expect("nine-source response geometry");
    admit_materialize(&mut server, &request, Some(&first_route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(first_route),
        vec![0xA9],
        now,
    );
    for index in 1..source_capacity {
        let hub = peer(format!("configured geometry hub {index}").as_bytes());
        let route = routes.mint_via(requester.clone(), hub);
        assert!(matches!(
            server
                .admit_server_request(&requester, &request, Some(&route), &local_peer, now,)
                .expect("attach configured alternate source"),
            ServerRequestAdmission::Existing
        ));
    }
    assert_eq!(server.outbound_attempt_count(), source_capacity);
    let posts = server.drain_outbound_chunks(source_capacity, now);
    assert_eq!(posts.len(), source_capacity);
    for post in &posts {
        assert!(acknowledge_reply_chunk(&mut server, post, now));
    }
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
}

#[test]
fn fifth_gate_from_one_hub_is_rejected_while_another_hub_progresses() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let hub_a = peer(b"gate cap hub a");
    let hub_b = peer(b"gate cap hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let mut server = MergeSidecarTransport::new();

    for index in 0..MAX_SERVER_REQUEST_GATES_PER_SOURCE {
        let requester = peer(format!("gate cap origin {index}").as_bytes());
        let request = routed_server_request(
            &base,
            requester.clone(),
            format!("gate cap request {index}").as_bytes(),
            1,
        );
        let route = routes.mint_via(requester.clone(), hub_a.clone());
        server
            .admit_server_request(&requester, &request, Some(&route), &local_peer, now)
            .expect("reserve one bounded authenticated-hub gate");
    }

    let additional_requester = peer(b"gate cap additional origin");
    let additional = routed_server_request(
        &base,
        additional_requester.clone(),
        b"gate cap additional request",
        1,
    );
    let additional_route = routes.mint_via(additional_requester.clone(), hub_a);
    assert!(matches!(
        server.admit_server_request(
            &additional_requester,
            &additional,
            Some(&additional_route),
            &local_peer,
            now,
        ),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        "network admission never rolls the responder generation"
    );

    let independent_requester = peer(b"gate cap independent origin");
    let independent = routed_server_request(
        &base,
        independent_requester.clone(),
        b"gate cap independent request",
        1,
    );
    let independent_route = routes.mint_via(independent_requester.clone(), hub_b);
    server
        .admit_server_request(
            &independent_requester,
            &independent,
            Some(&independent_route),
            &local_peer,
            now,
        )
        .expect("independent authenticated hub retains its own reservation");
    assert_eq!(
        server.source_gate_count(&ServerRequestSource::Authenticated(
            additional_route.source_key()
        )),
        MAX_SERVER_REQUEST_GATES_PER_SOURCE
    );
    assert_eq!(
        server.source_gate_count(&ServerRequestSource::Authenticated(
            independent_route.source_key()
        )),
        1
    );
    assert_eq!(server.server_request_gates.len(), 5);
    assert_eq!(server.server_gate_attempt_count(), 5);
}

#[test]
fn quiescent_multi_source_pressure_never_rolls_or_bypasses_source_caps() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, attacker, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let mut limits = MergeSidecarLimits::defaults();
    limits.server_request_gates_per_source = 2;
    let source_capacity = 2;
    let hubs = [
        peer(b"quiescent global roll hub a"),
        peer(b"quiescent global roll hub b"),
    ];
    let mut routes =
        NetworkReplyRouteTestFixture::with_source_capacity(hubs[0].clone(), source_capacity);
    let mut server = MergeSidecarTransport::open_durable(temp.path(), source_capacity, limits)
        .expect("open the small durable responder geometry");

    for sequence in 1..=limits.server_request_gates_per_source {
        let mut request = base.clone();
        request.semantic_sequence =
            semantic_sequence(u64::try_from(sequence).expect("small gate sequence fits u64"));
        request.closed_through = 0;
        request.bind_canonical_request_id();
        for hub in &hubs {
            let route = routes.mint_via(attacker.clone(), hub.clone());
            server
                .admit_server_request(&attacker, &request, Some(&route), &local_peer, now)
                .expect("fill every source with the same attacker's gate");
        }
        let selected = next_materialization(&mut server, now);
        server.cancel_unmaterialized_server_request(&selected.requester, &selected.request);
        persist_lifecycle(&mut server);
    }
    assert_eq!(
        server.server_gate_attempt_count(),
        limits.server_request_gates_per_source * source_capacity
    );
    assert!(
        !server.server_generation_is_terminal(),
        "retryable request gates keep the generation non-terminal"
    );
    for hub in &hubs {
        assert_eq!(
            server.source_gate_count(&ServerRequestSource::RecoveredAuthenticated(hub.clone())),
            limits.server_request_gates_per_source
        );
    }

    let honest = peer(b"quiescent global roll honest requester");
    let honest_request =
        routed_server_request(&base, honest.clone(), b"honest generation retry", 1);
    let honest_route = routes.mint_via(honest.clone(), hubs[0].clone());
    assert!(matches!(
        server.admit_server_request(
            &honest,
            &honest_request,
            Some(&honest_route),
            &local_peer,
            now,
        ),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(
        server.server_request_gates.len(),
        limits.server_request_gates_per_source
    );
    assert_eq!(
        server.server_gate_attempt_count(),
        limits.server_request_gates_per_source * source_capacity
    );
    drop(server);

    let restarted = MergeSidecarTransport::open_durable(temp.path(), source_capacity, limits)
        .expect("restart without changing the responder generation");
    assert_eq!(
        restarted.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(
        restarted.server_request_gates.len(),
        limits.server_request_gates_per_source
    );
}

#[test]
fn saturated_materializer_does_not_erase_same_request_alternate_session() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let requester = peer(b"shared session materialization origin");
    let request = routed_server_request(
        &base,
        requester.clone(),
        b"shared session materialization request",
        1,
    );
    let hub_a = peer(b"shared session materialization hub a");
    let hub_b = peer(b"shared session materialization hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a.clone());
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let source_b = ServerRequestSource::Authenticated(route_b.source_key());
    let mut server = MergeSidecarTransport::new();

    for index in 0..MAX_OUTBOUND_SESSIONS_PER_SOURCE {
        let filler_requester = peer(format!("session saturation origin {index}").as_bytes());
        let filler = routed_server_request(
            &base,
            filler_requester.clone(),
            format!("session saturation request {index}").as_bytes(),
            1,
        );
        let filler_route = routes.mint_via(filler_requester.clone(), hub_a.clone());
        admit_materialize(&mut server, &filler, Some(&filler_route), now);
        enqueue_test_response(&mut server, filler, Some(filler_route), vec![0x81], now);
    }

    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route_a), &local_peer, now)
            .expect("source A retains retryable work behind its full session budget"),
        ServerRequestAdmission::Existing
    ));
    server
        .admit_server_request(&requester, &request, Some(&route_b), &local_peer, now)
        .expect("source B makes the shared semantic request schedulable");
    let materialization = next_materialization(&mut server, now);
    assert_eq!(materialization.request, request);
    enqueue_test_response(
        &mut server,
        materialization.request,
        materialization.reply_route,
        vec![0x82],
        now,
    );

    let key = (requester.clone(), request.request_id);
    let transfer = &server.outbound[&key];
    assert!(matches!(
        transfer.chunks.as_slice(),
        [message]
            if matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.bytes.as_slice() == [0x82])
    ));
    assert_eq!(transfer.attempts.len(), 1);
    assert!(!transfer.attempts.contains_key(&source_a));
    assert!(transfer.attempts.contains_key(&source_b));
    let gate = &server.server_request_gates[&key];
    assert!(gate.attempts.contains_key(&source_a));
    assert!(gate.attempts.contains_key(&source_b));
    assert!(!gate.attempts[&source_a].materialization_authorized);
    assert_eq!(
        server.source_outbound_count(&source_a),
        MAX_OUTBOUND_SESSIONS_PER_SOURCE
    );
    assert_eq!(server.source_outbound_count(&source_b), 1);
    let posts = server.drain_outbound_chunks(3, now);
    let shared_post = posts
        .iter()
        .find(|post| {
            matches!(
                post,
                MergeSidecarPost {
                    reply_route: Some(route),
                    message,
                    ..
                } if route.same_delivery(&route_b)
                    && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                        if chunk.request_id == request.request_id)
            )
        })
        .expect("source B receives the shared response");
    let filler_post = posts
        .iter()
        .find(|post| {
            matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Chunk(chunk)
                    if chunk.request_id != request.request_id
            )
        })
        .expect("one source A filler is available to release");
    assert!(acknowledge_reply_chunk(&mut server, shared_post, now));
    assert!(
        !server.outbound.contains_key(&key),
        "the shared transfer retires after its only admitted source completes"
    );
    assert!(acknowledge_reply_chunk(&mut server, filler_post, now));
    assert_eq!(
        server.source_outbound_count(&source_a),
        MAX_OUTBOUND_SESSIONS_PER_SOURCE - 1
    );

    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a.clone()),
        vec![0x82],
        now,
    );
    assert!(server.drain_outbound_chunks(1, now).iter().any(|post| {
        matches!(
            post,
            MergeSidecarPost {
                reply_route: Some(route),
                message,
                ..
            } if route.same_delivery(&route_a)
                && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                    if chunk.request_id == request.request_id)
        )
    }));
}

#[test]
fn saturated_materializer_does_not_erase_same_request_alternate_bytes() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let requester = peer(b"shared byte materialization origin");
    let request = routed_server_request(
        &base,
        requester.clone(),
        b"shared byte materialization request",
        1,
    );
    let hub_a = peer(b"shared byte materialization hub a");
    let hub_b = peer(b"shared byte materialization hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a.clone());
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let source_b = ServerRequestSource::Authenticated(route_b.source_key());
    let mut server = MergeSidecarTransport::new();

    let filler_requester = peer(b"byte saturation origin");
    let filler = routed_server_request(
        &base,
        filler_requester.clone(),
        b"byte saturation request",
        MAX_OUTBOUND_BYTES_PER_SOURCE,
    );
    let filler_request_id = filler.request_id;
    let filler_key = (filler_requester.clone(), filler_request_id);
    let filler_route = routes.mint_via(filler_requester.clone(), hub_a);
    admit_materialize(&mut server, &filler, Some(&filler_route), now);
    enqueue_test_response(
        &mut server,
        filler,
        Some(filler_route),
        vec![0x91; MAX_OUTBOUND_BYTES_PER_SOURCE],
        now,
    );

    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route_a), &local_peer, now)
            .expect("source A retains retryable work behind its full byte budget"),
        ServerRequestAdmission::Existing
    ));
    server
        .admit_server_request(&requester, &request, Some(&route_b), &local_peer, now)
        .expect("source B makes the shared semantic request schedulable");
    let materialization = next_materialization(&mut server, now);
    assert_eq!(materialization.request, request);
    enqueue_test_response(
        &mut server,
        materialization.request,
        materialization.reply_route,
        vec![0x92],
        now,
    );

    let key = (requester.clone(), request.request_id);
    let transfer = &server.outbound[&key];
    assert!(matches!(
        transfer.chunks.as_slice(),
        [message]
            if matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.bytes.as_slice() == [0x92])
    ));
    assert_eq!(transfer.attempts.len(), 1);
    assert!(!transfer.attempts.contains_key(&source_a));
    assert!(transfer.attempts.contains_key(&source_b));
    let gate = &server.server_request_gates[&key];
    assert!(gate.attempts.contains_key(&source_a));
    assert!(gate.attempts.contains_key(&source_b));
    assert!(!gate.attempts[&source_a].materialization_authorized);
    assert_eq!(
        server.source_outbound_bytes(&source_a),
        MAX_OUTBOUND_BYTES_PER_SOURCE
    );
    assert_eq!(server.source_outbound_bytes(&source_b), 1);
    assert_eq!(
        server.global_outbound_bytes(),
        MAX_OUTBOUND_BYTES_PER_SOURCE + 1
    );
    let posts = server.drain_outbound_chunks(2, now);
    let shared_post = posts
        .iter()
        .find(|post| {
            matches!(
                post,
                MergeSidecarPost {
                    reply_route: Some(route),
                    message,
                    ..
                } if route.same_delivery(&route_b)
                    && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                        if chunk.request_id == request.request_id)
            )
        })
        .expect("source B receives the shared response");
    let filler_post = posts
        .iter()
        .find(|post| {
            matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Chunk(chunk)
                    if chunk.request_id == filler_request_id && chunk.chunk_index == 0
            )
        })
        .expect("source A's byte-filling response starts at chunk zero");
    assert!(acknowledge_reply_chunk(&mut server, shared_post, now));
    assert!(
        !server.outbound.contains_key(&key),
        "the shared transfer retires after its only admitted source completes"
    );
    assert!(acknowledge_reply_chunk(&mut server, filler_post, now));
    let filler_chunk_count =
        MAX_OUTBOUND_BYTES_PER_SOURCE.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
    for expected_index in 1..filler_chunk_count {
        let continued = server.drain_outbound_chunks(1, now);
        assert!(matches!(
            continued.as_slice(),
            [MergeSidecarPost { message, .. }]
                if matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                    if chunk.request_id == filler_request_id
                        && usize::try_from(chunk.chunk_index).ok() == Some(expected_index))
        ));
        assert!(acknowledge_reply_chunk(&mut server, &continued[0], now));
    }
    assert!(!server.outbound.contains_key(&filler_key));
    assert_eq!(server.source_outbound_bytes(&source_a), 0);

    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a.clone()),
        vec![0x92],
        now,
    );
    assert!(server.drain_outbound_chunks(1, now).iter().any(|post| {
        matches!(
            post,
            MergeSidecarPost {
                reply_route: Some(route),
                message,
                ..
            } if route.same_delivery(&route_a)
                && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                    if chunk.request_id == request.request_id)
        )
    }));
}

#[test]
fn reclaimed_source_releases_capacity_and_resumes_at_durable_cursor() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let requester = peer(b"reclaimed capacity resume origin");
    let response_len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let request = routed_server_request(
        &base,
        requester.clone(),
        b"reclaimed capacity resume request",
        response_len,
    );
    let response_bytes = vec![0xA5; response_len];
    let hub = peer(b"reclaimed capacity resume hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub.clone());
    let route_a = routes.mint_via(requester.clone(), hub.clone());
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();

    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a.clone()),
        response_bytes.clone(),
        now,
    );
    let first = server.drain_outbound_chunks(1, now);
    assert!(matches!(
        first.as_slice(),
        [MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        }] if route.same_delivery(&route_a)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.chunk_index == 0)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &first[0], now));
    assert_eq!(server.outbound[&key].attempts[&source_a].next_chunk, 1);
    let in_flight = drain_one(&mut server, now);
    assert!(matches!(
        in_flight.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1
    ));
    assert!(routes.retire(&route_a));
    assert_eq!(
        server
            .reclaim_inactive_outbound_attempts(now)
            .expect("reclaim the inactive source"),
        1
    );
    assert_eq!(server.source_outbound_count(&source_a), 0);
    assert!(!server.outbound.contains_key(&key));
    assert!(server.outbound_order.is_empty());
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Pending(1)
    );
    assert!(
        server.server_request_gates[&key].attempts[&source_a]
            .pending_flush_chunk
            .is_some()
    );

    let mut first_filler = None;
    for index in 0..MAX_OUTBOUND_SESSIONS_PER_SOURCE {
        let filler_requester = peer(format!("reclaimed capacity resume filler {index}").as_bytes());
        let filler = routed_server_request(
            &base,
            filler_requester.clone(),
            format!("reclaimed capacity resume filler request {index}").as_bytes(),
            1,
        );
        let filler_route = routes.mint_via(filler_requester.clone(), hub.clone());
        if first_filler.is_none() {
            first_filler = Some(filler.request_id);
        }
        admit_materialize(&mut server, &filler, Some(&filler_route), now);
        enqueue_test_response(&mut server, filler, Some(filler_route), vec![0xB6], now);
    }
    assert_eq!(
        server.source_outbound_count(&source_a),
        MAX_OUTBOUND_SESSIONS_PER_SOURCE
    );
    let route_a_reconnected = routes.mint_via(requester.clone(), hub);
    assert!(matches!(
        server
            .admit_server_request(
                &requester,
                &request,
                Some(&route_a_reconnected),
                &local_peer,
                now,
            )
            .expect("source A remains queued while its hub budget is full"),
        ServerRequestAdmission::Existing
    ));
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Pending(1)
    );
    assert!(!server.server_request_gates[&key].attempts[&source_a].materialization_authorized);

    let released = drain_one(&mut server, now);
    assert!(matches!(
        released.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk)
            if Some(chunk.request_id) == first_filler
    ));
    assert!(acknowledge_reply_chunk(&mut server, &released, now));
    assert_eq!(
        server.source_outbound_count(&source_a),
        MAX_OUTBOUND_SESSIONS_PER_SOURCE - 1
    );

    let materialization = next_materialization(&mut server, now);
    assert_eq!(materialization.request, request);
    assert!(
        materialization
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&route_a_reconnected))
    );
    enqueue_test_response(
        &mut server,
        materialization.request,
        materialization.reply_route,
        response_bytes,
        now,
    );
    let resumed = server
        .drain_outbound_chunks(usize::MAX, now)
        .into_iter()
        .find(|post| {
            post.reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&route_a_reconnected))
        })
        .expect("the reclaimed source resumes through its new tenure");
    assert!(matches!(
        resumed.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1
    ));
    assert!(acknowledge_reply_chunk(&mut server, &resumed, now));
    assert_eq!(
        server.server_request_gates[&key].attempts[&source_a].cursor,
        ServerResponseCursor::Complete
    );
}

#[test]
fn third_session_from_one_hub_is_rejected_while_another_hub_progresses() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let hub_a = peer(b"session cap hub a");
    let hub_b = peer(b"session cap hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let mut server = MergeSidecarTransport::new();

    for index in 0..MAX_OUTBOUND_SESSIONS_PER_SOURCE {
        let requester = peer(format!("session cap origin {index}").as_bytes());
        let request = routed_server_request(
            &base,
            requester.clone(),
            format!("session cap request {index}").as_bytes(),
            1,
        );
        let route = routes.mint_via(requester.clone(), hub_a.clone());
        admit_materialize(&mut server, &request, Some(&route), now);
        enqueue_test_response(&mut server, request, Some(route), vec![0x22], now);
    }

    let rejected_requester = peer(b"session cap rejected origin");
    let rejected = routed_server_request(
        &base,
        rejected_requester.clone(),
        b"session cap rejected request",
        1,
    );
    let rejected_route = routes.mint_via(rejected_requester.clone(), hub_a);
    assert!(matches!(
        server
            .admit_server_request(
                &rejected_requester,
                &rejected,
                Some(&rejected_route),
                &local_peer,
                now,
            )
            .expect("the cheap gate remains retryable without a terminating lookup"),
        ServerRequestAdmission::Existing
    ));

    let independent_requester = peer(b"session cap independent origin");
    let independent = routed_server_request(
        &base,
        independent_requester.clone(),
        b"session cap independent request",
        1,
    );
    let independent_route = routes.mint_via(independent_requester.clone(), hub_b);
    admit_materialize(&mut server, &independent, Some(&independent_route), now);
    enqueue_test_response(
        &mut server,
        independent,
        Some(independent_route.clone()),
        vec![0x44],
        now,
    );
    assert!(server.drain_outbound_chunks(3, now).iter().any(|post| {
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&independent_route))
    }));
}

#[test]
fn source_byte_overflow_is_rejected_while_another_hub_progresses() {
    let (_, _, _, base, now) = start_session(1, 3);
    let local_peer = base.responder.clone();
    let hub_a = peer(b"byte cap hub a");
    let hub_b = peer(b"byte cap hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let mut server = MergeSidecarTransport::new();

    let full_requester = peer(b"byte cap full origin");
    let full = routed_server_request(
        &base,
        full_requester.clone(),
        b"byte cap full request",
        MAX_OUTBOUND_BYTES_PER_SOURCE,
    );
    let full_route = routes.mint_via(full_requester.clone(), hub_a.clone());
    admit_materialize(&mut server, &full, Some(&full_route), now);
    enqueue_test_response(
        &mut server,
        full,
        Some(full_route),
        vec![0x55; MAX_OUTBOUND_BYTES_PER_SOURCE],
        now,
    );

    let overflow_requester = peer(b"byte cap overflow origin");
    let overflow = routed_server_request(
        &base,
        overflow_requester.clone(),
        b"byte cap overflow request",
        1,
    );
    let overflow_route = routes.mint_via(overflow_requester.clone(), hub_a);
    assert!(matches!(
        server
            .admit_server_request(
                &overflow_requester,
                &overflow,
                Some(&overflow_route),
                &local_peer,
                now,
            )
            .expect("retain bounded work without looking up bytes the source cannot own"),
        ServerRequestAdmission::Existing
    ));

    let independent_requester = peer(b"byte cap independent origin");
    let independent = routed_server_request(
        &base,
        independent_requester.clone(),
        b"byte cap independent request",
        1,
    );
    let independent_route = routes.mint_via(independent_requester.clone(), hub_b);
    admit_materialize(&mut server, &independent, Some(&independent_route), now);
    enqueue_test_response(
        &mut server,
        independent,
        Some(independent_route.clone()),
        vec![0x77],
        now,
    );
    assert!(server.drain_outbound_chunks(2, now).iter().any(|post| {
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&independent_route))
    }));
}

#[test]
fn outbound_chunk_drain_is_fair_across_bounded_sessions() {
    let (_, _, _, first, now) = start_session(MAX_CERTIFIED_MERGE_CHUNK_BYTES * 3, 3);
    let (_, _, _, mut second, _) = start_session(1, 3);
    second.semantic_sequence = semantic_sequence(2);
    second.bind_canonical_request_id();
    let mut server = MergeSidecarTransport::new();
    assert!(matches!(
        server
            .admit_server_request(&first.requester, &first, None, &first.responder, now,)
            .expect("admit first fair outbound response"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(
        &mut server,
        first.clone(),
        None,
        vec![0x11; MAX_CERTIFIED_MERGE_CHUNK_BYTES * 3],
        now,
    );
    assert!(matches!(
        server
            .admit_server_request(&second.requester, &second, None, &second.responder, now,)
            .expect("admit second fair outbound response"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(&mut server, second.clone(), None, vec![0x22], now);

    let posts = server.drain_outbound_chunks(2, now);
    assert_eq!(posts.len(), 2);
    let request_ids = posts
        .into_iter()
        .map(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Chunk(chunk) => chunk.request_id,
            CertifiedMergeSidecarMessage::Request(_)
            | CertifiedMergeSidecarMessage::Close(_)
            | CertifiedMergeSidecarMessage::CloseAck(_)
            | CertifiedMergeSidecarMessage::GenerationHint(_) => {
                panic!("response emitted a control message")
            }
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        request_ids,
        BTreeSet::from([first.request_id, second.request_id])
    );
}

#[test]
fn completed_short_session_replacement_cannot_starve_an_older_long_session() {
    let (_, _, _, mut short, now) = start_session(1, 3);
    let (_, _, _, mut long, _) = start_session(MAX_CERTIFIED_MERGE_CHUNK_BYTES * 3, 3);
    short.semantic_sequence = semantic_sequence(1);
    long.semantic_sequence = semantic_sequence(2);
    short.bind_canonical_request_id();
    long.bind_canonical_request_id();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"replacement fairness hub"));
    let short_route = routes.mint(short.requester.clone());
    let long_route = routes.mint(long.requester.clone());
    let mut server = MergeSidecarTransport::new();
    assert!(matches!(
        server
            .admit_server_request(
                &short.requester,
                &short,
                Some(&short_route),
                &short.responder,
                now,
            )
            .expect("admit initial short response"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(
        &mut server,
        short.clone(),
        Some(short_route.clone()),
        vec![0x11],
        now,
    );
    assert!(matches!(
        server
            .admit_server_request(
                &long.requester,
                &long,
                Some(&long_route),
                &long.responder,
                now,
            )
            .expect("admit initial long response"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(
        &mut server,
        long.clone(),
        Some(long_route),
        vec![0x22; MAX_CERTIFIED_MERGE_CHUNK_BYTES * 3],
        now,
    );

    let first = drain_one(&mut server, now);
    assert!(matches!(
        first.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.request_id == short.request_id
    ));
    assert!(acknowledge_reply_chunk(&mut server, &first, now));

    let mut replacement = short;
    replacement.semantic_sequence = semantic_sequence(3);
    replacement.closed_through = 1;
    replacement.bind_canonical_request_id();
    let replacement_route = routes.mint(replacement.requester.clone());
    assert!(matches!(
        server
            .admit_server_request(
                &replacement.requester,
                &replacement,
                Some(&replacement_route),
                &replacement.responder,
                now,
            )
            .expect("admit adversarial short replacement"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(
        &mut server,
        replacement,
        Some(replacement_route),
        vec![0x33],
        now,
    );

    let next = drain_one(&mut server, now);
    assert!(matches!(
        next.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk)
            if chunk.request_id == long.request_id && chunk.chunk_index == 0
    ));
    assert!(acknowledge_reply_chunk(&mut server, &next, now));
}

#[test]
fn tick_bounded_limit_one_alternates_saturated_requests_and_responses() {
    let now = Instant::now();
    let requester = peer(b"fair tick requester");
    let mut transport = MergeSidecarTransport::new();

    // Fill the per-peer inbound reservation so that, after one timeout,
    // every bounded tick has another fetch request ready to emit.
    for index in 0..MAX_INBOUND_SESSIONS_PER_PEER {
        let mut pending = reference(1, 3);
        pending.entry_hash = HashOf::from_untyped_unchecked(Hash::new([0xA5, index as u8]));
        let block_hash = HashOf::from_untyped_unchecked(Hash::new([0x5A, index as u8]));
        assert!(
            transport
                .defer_block(block_hash, 2, 0, pending, &requester, 1, now)
                .expect("register bounded inbound fetch")
                .is_some()
        );
    }

    let (_, _, _, response_request, _) = start_session(MAX_CERTIFIED_MERGE_CHUNK_BYTES * 3, 3);
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"fair tick response hub"));
    let response_route = routes.mint(response_request.requester.clone());
    assert!(matches!(
        transport
            .admit_server_request(
                &response_request.requester,
                &response_request,
                Some(&response_route),
                &response_request.responder,
                now,
            )
            .expect("admit bounded response"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(
        &mut transport,
        response_request,
        Some(response_route),
        vec![0xC3; MAX_CERTIFIED_MERGE_CHUNK_BYTES * 3],
        now,
    );

    let timed_out_at = now + REQUEST_TIMEOUT;
    let mut kinds = Vec::new();
    for _ in 0..6 {
        let posts = transport
            .tick_bounded(&requester, timed_out_at, 1)
            .expect("service one fair transport item");
        assert_eq!(posts.len(), 1, "bounded tick must use its one slot");
        let is_chunk = matches!(
            posts[0].message.as_ref(),
            CertifiedMergeSidecarMessage::Chunk(_)
        );
        if is_chunk {
            assert!(acknowledge_reply_chunk(
                &mut transport,
                &posts[0],
                timed_out_at
            ));
        }
        kinds.push(is_chunk);
    }
    assert_eq!(
        kinds,
        vec![true, false, true, false, true, false],
        "continuous inbound fetch pressure must neither starve response chunks nor be starved by them"
    );
}

#[test]
fn session_and_deferred_caps_fail_closed_without_unbounded_growth() {
    let now = Instant::now();
    let requester = peer(b"requester");
    let mut transport = MergeSidecarTransport::new();
    for index in 0..MAX_INBOUND_SESSIONS - RESERVED_DECIDED_INBOUND_SESSIONS {
        let mut reference = reference(1, 2);
        reference.entry_hash = HashOf::from_untyped_unchecked(Hash::new(index.to_le_bytes()));
        let block_hash = HashOf::from_untyped_unchecked(Hash::new([index as u8, 1]));
        transport
            .defer_block(block_hash, 2, 0, reference, &requester, 1, now)
            .expect("within session cap");
    }
    let mut overflow = reference(1, 2);
    overflow.entry_hash = HashOf::from_untyped_unchecked(Hash::new(b"overflow"));
    assert_eq!(
        transport.defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"overflow-block")),
            2,
            0,
            overflow,
            &requester,
            1,
            now,
        ),
        Err(MergeSidecarError::Capacity("inbound session count"))
    );
    let mut decided = reference(1, 2);
    decided.entry_hash = HashOf::from_untyped_unchecked(Hash::new(b"decided entry"));
    assert!(
        transport
            .defer_decided_block(
                HashOf::from_untyped_unchecked(Hash::new(b"decided block")),
                2,
                0,
                decided,
                &requester,
                1,
                now,
            )
            .expect("decided fetch owns reserved capacity")
            .is_some(),
        "ordinary requests must leave one global and per-holder slot for finality"
    );
    assert_eq!(transport.inbound_len(), MAX_INBOUND_SESSIONS);
}

#[test]
fn attacker_first_conflicting_reference_isolated_from_honest_session() {
    let (_, requester, honest, _, now) = start_session(64, 3);
    let attacker_block = HashOf::from_untyped_unchecked(Hash::new(b"attacker block"));
    let honest_block = HashOf::from_untyped_unchecked(Hash::new(b"honest decided block"));
    let mut attacker = honest.clone();
    attacker.encoded_len += 1;
    let mut transport = MergeSidecarTransport::new();
    transport
        .defer_block(attacker_block, 2, 0, attacker, &requester, 1, now)
        .expect("retain attacker-first exact reference independently");
    let honest_post = transport
        .defer_block(honest_block, 2, 0, honest.clone(), &requester, 1, now)
        .expect("conflicting metadata cannot poison honest registration")
        .expect("honest registration emits a request");
    let CertifiedMergeSidecarMessage::Request(honest_request) =
        Arc::unwrap_or_clone(honest_post.message)
    else {
        panic!("honest registration emitted a response chunk")
    };
    assert_eq!(transport.inbound_len(), 2);

    let responder = honest_request.responder.clone();
    assert!(matches!(
        transport
            .ingest_chunk(
                &responder,
                chunks(&honest_request, &[0_u8; 64]).remove(0),
                now,
            )
            .expect("complete honest exact-reference response"),
        ChunkIngestOutcome::Complete(_)
    ));
    let (deferred, _) = transport
        .finish_completed(
            honest.entry_hash,
            certified_merge_reference_digest(&honest),
            true,
            &requester,
            now,
        )
        .expect("persist honest request lifecycle");
    assert_eq!(deferred, vec![(honest_block, 2, 0)]);
    assert_eq!(
        transport.inbound_len(),
        1,
        "honest completion must not mutate the isolated attacker session"
    );
}

#[test]
fn same_hash_variant_saturation_cannot_crowd_out_decided_fetch() {
    let now = Instant::now();
    let requester = peer(b"requester");
    let mut transport = MergeSidecarTransport::new();
    let honest = reference(64, 3);
    for index in 0..MAX_INBOUND_SESSIONS - RESERVED_DECIDED_INBOUND_SESSIONS {
        let mut attacker = honest.clone();
        attacker.encoded_len = u64::try_from(index + 1).expect("fixture length fits u64");
        transport
            .defer_block(
                HashOf::from_untyped_unchecked(Hash::new([index as u8, 0xA1])),
                2,
                0,
                attacker,
                &requester,
                1,
                now,
            )
            .expect("ordinary attacker variant remains within its bounded partition");
    }
    assert_eq!(
        transport.defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"ordinary honest block")),
            2,
            0,
            honest.clone(),
            &requester,
            1,
            now,
        ),
        Err(MergeSidecarError::Capacity("inbound session count"))
    );
    assert!(
        transport
            .defer_decided_block(
                HashOf::from_untyped_unchecked(Hash::new(b"decided honest block")),
                2,
                0,
                honest,
                &requester,
                1,
                now,
            )
            .expect("decided same-hash reference bypasses ordinary variant saturation")
            .is_some()
    );
    assert_eq!(transport.inbound_len(), MAX_INBOUND_SESSIONS);
}

#[test]
fn unsent_request_restores_holder_and_backoff_state() {
    let (mut transport, requester, reference, first, now) = start_session(1, 3);
    transport
        .release_unsent_request(&first)
        .expect("persist unsent request lifecycle");
    let key = (
        reference.entry_hash,
        certified_merge_reference_digest(&reference),
    );
    let assembly = transport.inbound.get(&key).expect("retained exact session");
    assert_eq!(assembly.attempts, 0);
    assert_eq!(assembly.holder_cursor, 0);

    let reissued = transport
        .tick_bounded(&requester, now, 1)
        .expect("reissue released request")
        .into_iter()
        .find_map(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Request(request) => Some(request),
            CertifiedMergeSidecarMessage::Close(_)
            | CertifiedMergeSidecarMessage::CloseAck(_)
            | CertifiedMergeSidecarMessage::GenerationHint(_)
            | CertifiedMergeSidecarMessage::Chunk(_) => None,
        })
        .expect("unsent request is immediately reissued");
    assert_eq!(reissued.responder, first.responder);
    assert_ne!(
        reissued.request_id, first.request_id,
        "a reissued semantic occurrence must have a fresh canonical identity"
    );
    assert!(reissued.semantic_sequence > first.semantic_sequence);
    assert_eq!(reissued.closed_through, first.semantic_sequence.get());

    let rotated = transport
        .tick_bounded(&requester, now + REQUEST_TIMEOUT, 1)
        .expect("rotate timed-out request")
        .into_iter()
        .find_map(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Request(request) => Some(request),
            CertifiedMergeSidecarMessage::Close(_)
            | CertifiedMergeSidecarMessage::CloseAck(_)
            | CertifiedMergeSidecarMessage::GenerationHint(_)
            | CertifiedMergeSidecarMessage::Chunk(_) => None,
        })
        .expect("first real attempt expires at the base timeout");
    assert_ne!(rotated.responder, reissued.responder);

    let second_timeout = now + REQUEST_TIMEOUT + retry_timeout(REQUEST_TIMEOUT, 2);
    let forced_close = transport
        .tick_bounded(&requester, second_timeout, 1)
        .expect("service retained close debt before another late rotation")
        .pop()
        .expect("one bounded item remains ready");
    assert!(
        matches!(
            forced_close.message.as_ref(),
            CertifiedMergeSidecarMessage::Close(_)
        ),
        "consecutive late timeout ticks may defer a due Close at most once"
    );
    assert!(
        transport
            .tick_bounded(&requester, second_timeout, 1)
            .expect("resume the timed-out fetch after servicing one Close")
            .into_iter()
            .any(|post| matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Request(_)
            )),
        "Close debt service must retain the timed-out fetch for its next fair turn"
    );
}

#[test]
fn idle_request_retry_starts_strictly_after_the_fairness_cursor() {
    let now = Instant::now();
    let requester = peer(b"requester");
    let mut transport = MergeSidecarTransport::new();
    for index in 0..4_u8 {
        let mut candidate = reference(1, 1);
        candidate.entry_hash = HashOf::from_untyped_unchecked(Hash::new([0xF2, index]));
        transport
            .defer_block(
                HashOf::from_untyped_unchecked(Hash::new([0xB2, index])),
                2,
                0,
                candidate,
                &requester,
                1,
                now,
            )
            .expect("retain bounded session");
    }
    let cursor = transport
        .inbound_cursor
        .expect("at least one request was activated");
    let keys = transport.inbound.keys().copied().collect::<Vec<_>>();
    let start = keys.partition_point(|candidate| *candidate <= cursor);
    let expected = keys.get(start).copied().unwrap_or(keys[0]);

    let request = transport
        .tick_bounded(&requester, now + REQUEST_TIMEOUT, 1)
        .expect("service fairness successor")
        .into_iter()
        .find_map(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Request(request) => Some(request),
            CertifiedMergeSidecarMessage::Close(_)
            | CertifiedMergeSidecarMessage::CloseAck(_)
            | CertifiedMergeSidecarMessage::GenerationHint(_)
            | CertifiedMergeSidecarMessage::Chunk(_) => None,
        })
        .expect("one timed-out or idle request is scheduled");
    assert_eq!((request.entry_hash, request.reference_digest), expected);
}

#[test]
fn restart_drops_partial_assemblies() {
    let (mut transport, _, _, request, now) = start_session(MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1, 2);
    let responder = request.responder.clone();
    let bytes = vec![3_u8; MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1];
    assert!(matches!(
        transport.ingest_chunk(&responder, chunks(&request, &bytes).remove(0), now),
        Ok(ChunkIngestOutcome::Accepted)
    ));
    assert_eq!(transport.inbound_len(), 1);
    let restarted = MergeSidecarTransport::new();
    assert_eq!(restarted.inbound_len(), 0);
}

#[test]
fn durable_requester_restart_advances_sequence_and_carries_close_floor() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let requester = peer(b"durable requester");
    let reference = reference(64, 1);
    let mut durable_requester = default_durable_transport(temp.path());
    let first = durable_requester
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"durable requester block one")),
            2,
            0,
            reference.clone(),
            &requester,
            1,
            now,
        )
        .expect("defer first block")
        .expect("emit first request");
    let CertifiedMergeSidecarMessage::Request(first_request) = Arc::unwrap_or_clone(first.message)
    else {
        panic!("expected first request")
    };
    assert_eq!(first_request.semantic_sequence.get(), 1);
    assert_eq!(first_request.closed_through, 0);

    let local_peer = first_request.responder.clone();
    let hub = peer(b"durable requester live responder hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub);
    let first_route = routes.mint(requester.clone());
    let mut live_responder = MergeSidecarTransport::new();
    admit_materialize(&mut live_responder, &first_request, Some(&first_route), now);

    drop(durable_requester);
    let mut restarted_requester = default_durable_transport(temp.path());
    let recovered = &restarted_requester.request_streams[&local_peer];
    assert_eq!(recovered.next_sequence, 1);
    assert_eq!(recovered.closed_through, 1);
    assert_eq!(recovered.acknowledged_through, 0);
    assert!(recovered.open_sequences.is_empty());

    let second = restarted_requester
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"durable requester block two")),
            2,
            0,
            reference,
            &requester,
            1,
            now,
        )
        .expect("defer block after requester restart")
        .expect("emit request after requester restart");
    let CertifiedMergeSidecarMessage::Request(second_request) =
        Arc::unwrap_or_clone(second.message)
    else {
        panic!("expected second request")
    };
    assert_ne!(
        second_request.request_id, first_request.request_id,
        "restart recovery advances the exact semantic occurrence identity"
    );
    assert_eq!(second_request.semantic_sequence.get(), 2);
    assert_eq!(second_request.closed_through, 1);

    let second_route = routes
        .redeliver(&first_route)
        .expect("same live responder connection delivers sequence two");
    admit_materialize(
        &mut live_responder,
        &second_request,
        Some(&second_route),
        now,
    );
    assert_eq!(
        live_responder
            .server_streams
            .get(&requester)
            .map(|stream| stream.closed_through),
        Some(1)
    );
    assert_eq!(
        live_responder
            .server_streams
            .get(&requester)
            .map(|stream| stream.highest_sequence),
        Some(2)
    );
    assert_eq!(
        live_responder.server_request_gates[&(requester.clone(), second_request.request_id)]
            .semantic_sequence
            .get(),
        2
    );
}

#[test]
fn durable_requester_crash_before_send_closes_unobserved_sequence() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let requester = peer(b"durable pre-send requester");
    let reference = reference(64, 1);
    let mut client = default_durable_transport(temp.path());
    let unsent = client
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"durable unsent block")),
            2,
            0,
            reference,
            &requester,
            1,
            now,
        )
        .expect("persist request before send")
        .expect("allocate request before crash");
    let CertifiedMergeSidecarMessage::Request(unsent_request) =
        Arc::unwrap_or_clone(unsent.message)
    else {
        panic!("expected an unsent request")
    };
    let responder = unsent_request.responder.clone();
    drop(client);

    let mut restarted = default_durable_transport(temp.path());
    let close_post = restarted
        .tick_bounded(&requester, now, 1)
        .expect("schedule recovered close")
        .pop()
        .expect("unobserved durable sequence still requires a close");
    let CertifiedMergeSidecarMessage::Close(close) = Arc::unwrap_or_clone(close_post.message)
    else {
        panic!("recovered work must emit Close")
    };
    assert_eq!(close.closed_through, unsent_request.semantic_sequence.get());

    let mut fresh_responder = MergeSidecarTransport::new();
    let ack_post = fresh_responder
        .admit_server_close(&requester, &close, None, &responder)
        .expect("first-observation close is acknowledged statelessly");
    let CertifiedMergeSidecarMessage::CloseAck(ack) = Arc::unwrap_or_clone(ack_post.message) else {
        panic!("first-observation close must be acknowledged")
    };
    assert_eq!(fresh_responder.server_stream_count_for_test(), 0);
    assert_eq!(fresh_responder.server_request_gate_count_for_test(), 0);
    assert_eq!(fresh_responder.server_request_attempt_count_for_test(), 0);
    assert!(
        restarted
            .acknowledge_close(&responder, &ack, &requester)
            .expect("acknowledge recovered close")
    );
    assert!(
        restarted
            .tick_bounded(&requester, now + REQUEST_TIMEOUT, 1)
            .expect("service terminated recovered stream")
            .is_empty(),
        "the exact close ACK terminates local recovery work"
    );
}

#[test]
fn durable_stream_epochs_and_service_generations_bound_peer_churn() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let reply_source_capacity = DEFAULT_REPLY_SOURCE_CAPACITY;
    let limits = MergeSidecarLimits::defaults();
    let churn = MAX_CERTIFIED_MERGE_SEMANTIC_PEERS;
    let initial_server_roster = (0..churn)
        .map(|index| peer(format!("semantic requester {index}").as_bytes()))
        .collect::<Vec<_>>();
    let initial_server_roster_digest =
        canonical_merge_sidecar_roster_digest(&initial_server_roster);
    let mut transport = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        reply_source_capacity,
        limits,
        initial_server_roster.len(),
        initial_server_roster_digest,
    )
    .expect("open durable churn fixture");

    let mut allocated_epochs = BTreeSet::new();
    for index in 0..churn {
        let responder = peer(format!("semantic responder {index}").as_bytes());
        let (epoch, sequence, closed_through) = transport
            .allocate_request_sequence(&responder)
            .expect("one requester stream fits each bounded semantic responder");
        assert!(
            allocated_epochs.insert(epoch),
            "requester-issued stream epochs are globally unique"
        );
        assert_eq!(sequence.get(), 1);
        assert_eq!(closed_through, 0);
        transport.close_request_sequence(&responder, epoch, sequence);
    }
    assert_eq!(
        transport.request_streams.len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );
    assert_eq!(
        transport.next_stream_epoch,
        u64::try_from(churn).expect("bounded churn count fits u64")
    );
    let blocked_responder = peer(b"semantic responder blocked by close debt");
    let full_requester_snapshot = lifecycle_snapshot(&transport);
    assert!(matches!(
        transport.allocate_request_sequence(&blocked_responder),
        Err(MergeSidecarError::Capacity(
            "requester semantic responder geometry"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&transport),
        full_requester_snapshot,
        "capacity must not discard a durable Close which still needs an exact ACK"
    );

    let (_, _, _, base_request, _) = start_session(1, 1);
    let local_peer = base_request.responder.clone();
    let mut delayed_request = None;
    for requester in &initial_server_roster {
        let requester = requester.clone();
        let request = routed_server_request(&base_request, requester.clone(), b"semantic", 1);
        admit_materialize(&mut transport, &request, None, now);
        delayed_request.get_or_insert((requester.clone(), request.clone()));
        let mut close = CertifiedMergeSidecarCloseV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            service_generation: request.service_generation,
            stream_epoch: request.stream_epoch,
            closed_through: request.semantic_sequence.get(),
            close_id: Hash::prehashed([0; Hash::LENGTH]),
            requester: requester.clone(),
            responder: local_peer.clone(),
        };
        close.bind_canonical_close_id();
        transport
            .admit_server_close(&requester, &close, None, &local_peer)
            .expect("retire the requester's only active semantic gate");
        assert_eq!(transport.drain_closed_server_prefixes().len(), 1);
        transport.confirm_closed_server_prefix_handoff();
        assert!(transport.server_request_gates.is_empty());
    }
    assert_eq!(
        transport.server_streams.len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );
    let extra_requester = peer(b"semantic requester beyond roster");
    let mut extra_request =
        routed_server_request(&base_request, extra_requester.clone(), b"extra", 1);
    let full_terminal_snapshot = lifecycle_snapshot(&transport);
    assert!(matches!(
        transport.admit_server_request(&extra_requester, &extra_request, None, &local_peer, now,),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&transport),
        full_terminal_snapshot,
        "same-roster peer churn cannot advance a responder generation"
    );

    let mut changed_server_roster = initial_server_roster.clone();
    changed_server_roster[0] = extra_requester.clone();
    let changed_server_roster_digest =
        canonical_merge_sidecar_roster_digest(&changed_server_roster);
    transport = transport
        .rehydrate_with_exact_geometry(
            reply_source_capacity,
            limits,
            changed_server_roster.len(),
            changed_server_roster_digest.clone(),
            now,
        )
        .expect("a certified changed roster advances the terminal responder generation");
    let mut stale_routes = NetworkReplyRouteTestFixture::with_source_capacity(
        peer(b"durable churn stale reply hub"),
        reply_source_capacity,
    );
    let extra_route = stale_routes.mint(extra_requester.clone());
    let ServerRequestAdmission::GenerationHint(post) = transport
        .admit_server_request(
            &extra_requester,
            &extra_request,
            Some(&extra_route),
            &local_peer,
            now,
        )
        .expect("old-generation traffic receives the changed-roster fence")
    else {
        panic!("changed-roster stale traffic must receive a GenerationHint")
    };
    assert!(
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&extra_route)),
        "the stale fence retains the exact authenticated delivery"
    );
    let CertifiedMergeSidecarMessage::GenerationHint(hint) = Arc::unwrap_or_clone(post.message)
    else {
        unreachable!("changed-roster stale traffic emits an exact Hint")
    };
    assert_eq!(
        hint.observed_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(hint.current_generation, service_generation(2));
    assert_eq!(
        hint.observed_message_hash,
        HashOf::new(&extra_request).into()
    );
    assert_eq!(hint.hint_id, hint.canonical_hint_id());
    assert_eq!(transport.server_service_generation, service_generation(2));
    assert!(transport.server_streams.is_empty());
    assert!(transport.server_request_gates.is_empty());
    assert_eq!(
        transport.drain_closed_server_prefixes().len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );

    let (delayed_requester, delayed_request) =
        delayed_request.expect("retain one compacted request");
    let delayed_route = stale_routes.mint(delayed_requester.clone());
    assert!(matches!(
        transport
            .admit_server_request(
                &delayed_requester,
                &delayed_request,
                Some(&delayed_route),
                &local_peer,
                now,
            )
            .expect("a delayed compacted request is answered statelessly"),
        ServerRequestAdmission::GenerationHint(_)
    ));
    assert!(
        !transport.server_streams.contains_key(&delayed_requester),
        "old-generation replay must not recreate a per-peer tombstone"
    );

    extra_request.service_generation = hint.current_generation;
    extra_request.bind_canonical_request_id();
    admit_materialize(&mut transport, &extra_request, None, now);
    let mut extra_close = CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: extra_request.service_generation,
        stream_epoch: extra_request.stream_epoch,
        closed_through: extra_request.semantic_sequence.get(),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: extra_requester.clone(),
        responder: local_peer.clone(),
    };
    extra_close.bind_canonical_close_id();
    transport
        .admit_server_close(&extra_requester, &extra_close, None, &local_peer)
        .expect("terminate the new-generation server stream");
    assert_eq!(transport.drain_closed_server_prefixes().len(), 1);
    assert!(transport.server_request_gates.is_empty());
    persist_lifecycle(&mut transport);
    let durable_epoch_high_water = transport.next_stream_epoch;
    drop(transport);

    let mut restarted = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        reply_source_capacity,
        limits,
        changed_server_roster.len(),
        changed_server_roster_digest,
    )
    .expect("restore compacted semantic streams under the changed roster");
    assert_eq!(
        restarted.request_streams.len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );
    assert_eq!(restarted.server_streams.len(), 1);
    assert!(restarted.server_request_gates.is_empty());
    assert_eq!(restarted.next_stream_epoch, durable_epoch_high_water);
    assert_eq!(restarted.server_service_generation, hint.current_generation);

    let post_restart_responder = peer(b"post-restart semantic responder");
    let restart_snapshot = lifecycle_snapshot(&restarted);
    assert!(matches!(
        restarted.allocate_request_sequence(&post_restart_responder),
        Err(MergeSidecarError::Capacity(
            "requester semantic responder geometry"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&restarted),
        restart_snapshot,
        "restart must retain every unacknowledged Close before admitting peer churn"
    );

    let close_requester = peer(b"post-restart Close requester");
    let releasable_responder = peer(b"semantic responder 0");
    let close = restarted
        .begin_close(&close_requester, &releasable_responder, now)
        .and_then(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Close(close) => Some(close),
            _ => None,
        })
        .expect("the retained requester stream retries its exact Close");
    let ack = CertifiedMergeSidecarCloseAckV1 {
        version: close.version,
        service_generation: close.service_generation,
        stream_epoch: close.stream_epoch,
        closed_through: close.closed_through,
        close_id: close.close_id,
        requester: close.requester,
        responder: close.responder,
    };
    assert!(
        restarted
            .acknowledge_close(&releasable_responder, &ack, &close_requester)
            .expect("an exact CloseAck releases one requester-stream slot")
    );
    let (post_restart_epoch, sequence, closed_through) = restarted
        .allocate_request_sequence(&post_restart_responder)
        .expect("an exact CloseAck permits a fresh globally unique epoch");
    assert_eq!(post_restart_epoch.get(), durable_epoch_high_water + 1);
    assert_eq!((sequence.get(), closed_through), (1, 0));
    assert!(!allocated_epochs.contains(&post_restart_epoch));
    restarted.close_request_sequence(&post_restart_responder, post_restart_epoch, sequence);

    let snapshot = lifecycle_snapshot(&restarted);
    assert_eq!(
        snapshot.payload.geometry.runtime.semantic_peer_capacity,
        u64::try_from(MAX_CERTIFIED_MERGE_SEMANTIC_PEERS).expect("protocol roster bound fits u64")
    );

    let mut oversized_requesters = snapshot.payload.clone();
    oversized_requesters
        .request_streams
        .push(RequestStreamLifecycleV3 {
            responder: peer(b"oversized durable responder"),
            service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
            stream_epoch: stream_epoch(snapshot.payload.next_stream_epoch + 1),
            next_sequence: 1,
            closed_through: 1,
            acknowledged_through: 0,
        });
    let mut fresh = MergeSidecarTransport::with_limits(reply_source_capacity, limits)
        .expect("construct fresh restore target");
    assert!(matches!(
        fresh.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(oversized_requesters),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("exceeds configured source geometry")
    ));

    let server_service_generation = snapshot.payload.server_service_generation;
    let mut oversized_responders = snapshot.payload;
    for index in 0..MAX_CERTIFIED_MERGE_SEMANTIC_PEERS {
        oversized_responders
            .server_streams
            .push(ServerStreamLifecycleV3 {
                requester: peer(format!("oversized durable requester {index}").as_bytes()),
                service_generation: server_service_generation,
                stream_epoch: stream_epoch(1),
                closed_through: 1,
                highest_sequence: 1,
            });
    }
    assert!(matches!(
        fresh.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(oversized_responders),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("exceeds configured source geometry")
    ));
}

#[test]
fn service_generation_rollover_journal_failure_is_fail_atomic() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut server = durable_transport(temp.path(), limits);
    for index in 0..MAX_CERTIFIED_MERGE_SEMANTIC_PEERS {
        server.server_streams.insert(
            peer(format!("durable generation requester {index}").as_bytes()),
            ServerStreamState {
                stream_epoch: stream_epoch(1),
                closed_through: 1,
                highest_sequence: 1,
            },
        );
    }
    persist_lifecycle(&mut server);
    let before = lifecycle_snapshot(&server);
    let changed_roster = vec![peer(b"durable rollover changed roster")];
    server.obstruct_lifecycle_journal_temp_for_test();

    assert!(matches!(
        server.transition_server_service_generation_for_test(&changed_roster),
        Err(MergeSidecarError::LifecycleJournal(_))
    ));
    assert_eq!(
        lifecycle_snapshot(&server),
        before,
        "failed durable replacement must not install a generation or clear state"
    );
    assert!(server.pending_server_closures.is_empty());

    let journal = server
        .lifecycle_journal
        .as_ref()
        .expect("durable server retains its lifecycle journal");
    assert!(matches!(
        journal.load(),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("unsafe lifecycle journal temp artifact")
    ));
    fs::remove_dir(journal.temp_path()).expect("remove the injected state obstruction");
    assert_eq!(
        journal
            .load()
            .expect("load the durable predecessor")
            .expect("the predecessor snapshot remains durable"),
        before
    );
    drop(server);
    let mut restarted = durable_transport(temp.path(), limits);
    assert_eq!(
        restarted.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(
        restarted.server_streams.len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );
    assert_eq!(lifecycle_snapshot(&restarted), before);

    restarted
        .transition_server_service_generation_for_test(&changed_roster)
        .expect("commit the complete successor after recovery");
    let successor = lifecycle_snapshot(&restarted);
    assert_eq!(
        successor.payload.server_service_generation,
        service_generation(2)
    );
    assert!(successor.payload.server_streams.is_empty());
    assert!(successor.payload.server_request_gates.is_empty());
    assert_eq!(
        restarted
            .lifecycle_journal
            .as_ref()
            .expect("restarted server retains its lifecycle journal")
            .load()
            .expect("load the durable successor")
            .expect("the successor snapshot is durable"),
        successor
    );
}
