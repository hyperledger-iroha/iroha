#[test]
fn reused_actor_ordinals_under_different_tenures_are_rejected_atomically() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let hub_a = peer(b"ordinal collision hub a");
    let hub_b = peer(b"ordinal collision hub b");
    let hub_c = peer(b"connection ordinal collision hub c");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a.clone()),
        vec![0xA6; len],
        now,
    );
    let in_flight = drain_one(&mut server, now);
    assert!(matches!(
        in_flight.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0
    ));

    let forged_delivery_ordinal = routes
        .forge_equal_ordinal_different_tenure(&route_a, requester.clone(), hub_b)
        .expect("forge an actor-global ordinal collision for the adversarial test");
    assert!(route_a.equal_ordinal_different_tenure(&forged_delivery_ordinal));
    let forged_connection_ordinal = routes
        .forge_equal_connection_ordinal_different_tenure(&route_a, requester.clone(), hub_c)
        .expect("forge an actor-global connection ordinal collision for the adversarial test");
    assert!(route_a.equal_connection_ordinal_different_tenure(&forged_connection_ordinal));
    let forged_sources = [
        ServerRequestSource::Authenticated(forged_delivery_ordinal.source_key()),
        ServerRequestSource::Authenticated(forged_connection_ordinal.source_key()),
    ];
    assert!(forged_sources.iter().all(|source| source != &source_a));

    let key = (requester.clone(), request.request_id);
    for forged in [&forged_delivery_ordinal, &forged_connection_ordinal] {
        let gate_attempts_before = server.server_gate_attempt_count();
        let outbound_attempts_before = server.outbound_attempt_count();
        let outbound_bytes_before = server.global_outbound_bytes();
        let outbound_order_before = server.outbound_order.len();
        assert!(matches!(
            server.admit_server_request(&requester, &request, Some(forged), &local_peer, now,),
            Err(MergeSidecarError::UnsolicitedResponse)
        ));

        assert_eq!(server.server_gate_attempt_count(), gate_attempts_before);
        assert_eq!(server.outbound_attempt_count(), outbound_attempts_before);
        assert_eq!(server.global_outbound_bytes(), outbound_bytes_before);
        assert_eq!(server.outbound_order.len(), outbound_order_before);
    }
    let gate = &server.server_request_gates[&key];
    assert_eq!(gate.attempts.len(), 1);
    assert!(
        forged_sources
            .iter()
            .all(|source| !gate.attempts.contains_key(source))
    );
    let gate_attempt = &gate.attempts[&source_a];
    assert!(
        gate_attempt
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&route_a))
    );
    assert_eq!(gate_attempt.cursor, ServerResponseCursor::Pending(0));
    let transfer = &server.outbound[&key];
    assert_eq!(transfer.attempts.len(), 1);
    assert!(
        forged_sources
            .iter()
            .all(|source| !transfer.attempts.contains_key(source))
    );
    let attempt = &transfer.attempts[&source_a];
    assert!(
        attempt
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&route_a))
    );
    assert_eq!(attempt.next_chunk, 0);
    assert_eq!(attempt.in_flight_chunk, Some(0));
    assert!(!attempt.queued);

    assert!(acknowledge_reply_chunk(&mut server, &in_flight, now));
    let continued = drain_one(&mut server, now);
    assert!(matches!(
        &continued,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&route_a)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &continued, now));
    assert!(server.outbound.is_empty());
}

#[test]
fn inactive_source_reclamation_releases_budget_and_reconnect_rematerializes() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let hub = peer(b"source teardown hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub);
    let route = routes.mint(requester.clone());
    let source = ServerRequestSource::Authenticated(route.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route.clone()),
        vec![0xA4; len],
        now,
    );
    let first = drain_one(&mut server, now);
    assert!(matches!(
        first.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0
    ));
    assert!(acknowledge_reply_chunk(&mut server, &first, now));
    assert_eq!(server.source_outbound_count(&source), 1);
    assert_eq!(server.source_outbound_bytes(&source), len);

    assert!(routes.retire(&route));
    assert!(
        server
            .tick_bounded(&local_peer, now, 0)
            .expect("reclaim retired source")
            .is_empty()
    );
    assert!(!server.outbound.contains_key(&key));
    assert!(server.outbound_order.is_empty());
    assert_eq!(server.source_outbound_count(&source), 0);
    assert_eq!(server.source_outbound_bytes(&source), 0);
    assert_eq!(
        server.server_request_gates[&key].attempts[&source].cursor,
        ServerResponseCursor::Pending(1)
    );
    assert!(server.server_request_gates[&key].attempts[&source].materialization_retryable);

    let reconnect_at = now + Duration::from_secs(301);
    let reconnected = routes.mint(requester.clone());
    assert!(matches!(
        server
            .admit_server_request(
                &requester,
                &request,
                Some(&reconnected),
                &local_peer,
                reconnect_at,
            )
            .expect("delayed reconnect reacquires fair materialization authority"),
        ServerRequestAdmission::Materialize
    ));
    enqueue_test_response(
        &mut server,
        request,
        Some(reconnected.clone()),
        vec![0xA4; len],
        reconnect_at,
    );
    let continued = server
        .drain_outbound_chunks(1, reconnect_at)
        .pop()
        .expect("reconnect resumes after acknowledged source progress");
    assert!(matches!(
        &continued,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&reconnected)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(acknowledge_reply_chunk(
        &mut server,
        &continued,
        reconnect_at
    ));
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    assert_eq!(server.source_outbound_count(&source), 0);
    assert_eq!(server.source_outbound_bytes(&source), 0);
}

#[test]
fn later_delivery_preserves_the_current_source_cursor() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"later delivery hub"));
    let first_route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&first_route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(first_route.clone()),
        vec![0x5A; len],
        now,
    );
    let first = drain_one(&mut server, now);
    assert!(matches!(
        &first,
        MergeSidecarPost {
            message,
            ..
        } if matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0)
    ));

    let later_route = routes
        .redeliver(&first_route)
        .expect("mint later delivery on the retained tenure");
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&later_route), &local_peer, now)
            .expect("update only this source delivery"),
        ServerRequestAdmission::Existing
    ));
    assert!(
        acknowledge_reply_chunk(&mut server, &first, now),
        "an actor receipt from an earlier delivery remains valid on the same tenure"
    );
    let continued = drain_one(&mut server, now);
    assert!(matches!(
        &continued,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&later_route)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &continued, now));
    assert!(server.outbound.is_empty());
}

#[test]
fn later_delivery_while_chunk_is_in_flight_waits_for_flush_before_next_emit() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"in-flight delivery hub"));
    let first_route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&first_route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(first_route.clone()),
        vec![0xD4; len],
        now,
    );
    let first = drain_one(&mut server, now);

    let later_route = routes
        .redeliver(&first_route)
        .expect("mint later delivery on the retained tenure");
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&later_route), &local_peer, now)
            .expect("rebind only this source delivery"),
        ServerRequestAdmission::Existing
    ));
    assert!(
        server.drain_outbound_chunks(1, now).is_empty(),
        "a same-tenure redelivery cannot emit the in-flight current chunk twice"
    );

    assert!(acknowledge_reply_chunk(&mut server, &first, now));
    let next = drain_one(&mut server, now);
    assert!(matches!(
        &next,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&later_route)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &next, now));
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
}

#[test]
fn late_old_exact_item_receipt_completes_reconnected_attempt_once() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let _local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"receipt tenure hub"));
    let old_route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&old_route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(old_route.clone()),
        vec![0xC7; len],
        now,
    );
    let old_zero = drain_one(&mut server, now);
    assert!(acknowledge_reply_chunk(&mut server, &old_zero, now));
    let old_one = drain_one(&mut server, now);
    let late_old_receipt = reply_chunk_admission(&old_one);

    assert!(routes.retire(&old_route));
    let reconnected = routes.mint(requester.clone());
    admit_materialize(&mut server, &request, Some(&reconnected), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(reconnected.clone()),
        vec![0xC7; len],
        now,
    );
    let new_one = drain_one(&mut server, now);
    assert!(matches!(
        &new_one,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_tenure(&reconnected)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(
        server
            .acknowledge_outbound_chunk(&late_old_receipt, now)
            .expect("the old successful flush completes the same source item once")
    );
    assert!(
        server.drain_outbound_chunks(1, now).is_empty(),
        "the old receipt cancels the queued reconnect retry"
    );
    assert!(
        !acknowledge_reply_chunk(&mut server, &new_one, now),
        "the queued reconnect receipt is terminal after the old exact item wins"
    );
    assert!(server.outbound.is_empty());

    {
        let (_, requester, _, request, now) = start_session(1, 3);
        let local_peer = request.responder.clone();
        let mut routes =
            NetworkReplyRouteTestFixture::new(peer(b"receipt reconnect-before-redrain hub"));
        let old_route = routes.mint(requester.clone());
        let mut server = MergeSidecarTransport::new();
        admit_materialize(&mut server, &request, Some(&old_route), now);
        enqueue_test_response(
            &mut server,
            request.clone(),
            Some(old_route.clone()),
            vec![0xC8],
            now,
        );
        let old_post = drain_one(&mut server, now);
        let old_receipt = reply_chunk_admission(&old_post);
        let reconnected = routes.mint(requester.clone());
        assert!(matches!(
            server
                .admit_server_request(&requester, &request, Some(&reconnected), &local_peer, now,)
                .expect("overlapping reconnect requeues the retained current item"),
            ServerRequestAdmission::Existing
        ));
        assert!(
            server
                .acknowledge_outbound_chunk(&old_receipt, now)
                .expect("the old successful flush wins before reconnect redrain")
        );
        assert!(
            !server
                .acknowledge_outbound_chunk(&old_receipt, now)
                .expect("the pre-redrain receipt is consumed once")
        );
        assert!(server.outbound.is_empty());
        assert!(server.outbound_order.is_empty());
    }

    {
        let (_, requester, _, request, now) = start_session(1, 3);
        let local_peer = request.responder.clone();
        let mut routes =
            NetworkReplyRouteTestFixture::new(peer(b"receipt prune-before-reconnect hub"));
        let old_route = routes.mint(requester.clone());
        let source = ServerRequestSource::Authenticated(old_route.source_key());
        let key = (requester.clone(), request.request_id);
        let mut server = MergeSidecarTransport::new();
        admit_materialize(&mut server, &request, Some(&old_route), now);
        enqueue_test_response(
            &mut server,
            request.clone(),
            Some(old_route.clone()),
            vec![0xD1],
            now,
        );
        let old_post = drain_one(&mut server, now);
        let old_receipt = reply_chunk_admission(&old_post);
        assert!(routes.retire(&old_route));
        assert!(
            server
                .tick_bounded(&local_peer, now, 0)
                .expect("reclaim retired source")
                .is_empty()
        );
        assert!(!server.outbound.contains_key(&key));
        assert!(server.outbound_order.is_empty());
        assert_eq!(
            server.server_request_gates[&key].attempts[&source].cursor,
            ServerResponseCursor::Pending(0)
        );
        assert!(
            server
                .acknowledge_outbound_chunk(&old_receipt, now)
                .expect("the durable marker accepts the old successful flush after reclamation")
        );
        assert!(server.outbound.is_empty());
        assert_eq!(
            server.server_request_gates[&key].attempts[&source].cursor,
            ServerResponseCursor::Complete
        );
        assert!(
            server.server_request_gates[&key].attempts[&source]
                .pending_flush_chunk
                .is_none()
        );
        assert!(
            !server
                .acknowledge_outbound_chunk(&old_receipt, now)
                .expect("the exact old receipt is consumed only once")
        );
        let reconnected = routes.mint(requester.clone());
        assert!(matches!(
            server
                .admit_server_request(&requester, &request, Some(&reconnected), &local_peer, now,)
                .expect("the completed source remains terminal after reconnect"),
            ServerRequestAdmission::Existing
        ));
    }

    {
        let (_, _, _, base, now) = start_session(1, 3);
        let local_peer = base.responder.clone();
        let requester_a = peer(b"receipt rematerialization origin a");
        let requester_b = peer(b"receipt rematerialization origin b");
        let request_a = routed_server_request(
            &base,
            requester_a.clone(),
            b"receipt rematerialization request a",
            1,
        );
        let request_b = routed_server_request(
            &base,
            requester_b.clone(),
            b"receipt rematerialization request b",
            1,
        );
        let hub_a = peer(b"receipt rematerialization hub a");
        let hub_b = peer(b"receipt rematerialization hub b");
        let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
        let route_a = routes.mint_via(requester_a.clone(), hub_a);
        let route_b = routes.mint_via(requester_b.clone(), hub_b);
        let key_a = (requester_a.clone(), request_a.request_id);
        let key_b = (requester_b.clone(), request_b.request_id);
        let mut server = MergeSidecarTransport::new();
        for (requester, request, route, byte) in [
            (&requester_a, &request_a, &route_a, 0xE1),
            (&requester_b, &request_b, &route_b, 0xE2),
        ] {
            assert!(matches!(
                server
                    .admit_server_request(requester, request, Some(route), &local_peer, now,)
                    .expect("admit an independent rematerialization source"),
                ServerRequestAdmission::Materialize
            ));
            enqueue_test_response(
                &mut server,
                request.clone(),
                Some(route.clone()),
                vec![byte],
                now,
            );
        }
        let posts = server.drain_outbound_chunks(2, now);
        let old_a = posts
            .iter()
            .find(|post| post.peer == requester_a)
            .expect("source A owns its old writer item");
        let sibling_b = posts
            .iter()
            .find(|post| post.peer == requester_b)
            .expect("source B owns an independent writer item");
        let old_a_receipt = reply_chunk_admission(old_a);
        let sibling_b_receipt = reply_chunk_admission(sibling_b);

        assert!(routes.retire(&route_a));
        assert!(
            server
                .tick_bounded(&local_peer, now, 0)
                .expect("reclaim retired source")
                .is_empty()
        );
        assert!(!server.outbound.contains_key(&key_a));
        assert!(server.outbound.contains_key(&key_b));
        let reconnected_a = routes.mint(requester_a.clone());
        admit_materialize(&mut server, &request_a, Some(&reconnected_a), now);
        enqueue_test_response(
            &mut server,
            request_a.clone(),
            Some(reconnected_a.clone()),
            vec![0xE1],
            now,
        );
        let retry_a = drain_one(&mut server, now);
        assert!(matches!(
            &retry_a,
            MergeSidecarPost {
                reply_route: Some(route),
                ..
            } if route.same_delivery(&reconnected_a)
        ));
        assert!(
            server
                .acknowledge_outbound_chunk(&old_a_receipt, now)
                .expect("old flush wins before the reconnect retry completes")
        );
        assert!(
            !server
                .acknowledge_outbound_chunk(&old_a_receipt, now)
                .expect("the pre-rematerialization receipt advances exactly once")
        );
        assert!(
            !acknowledge_reply_chunk(&mut server, &retry_a, now),
            "the queued reconnect retry is terminal after the old flush wins"
        );
        assert!(!server.outbound.contains_key(&key_a));
        assert!(server.outbound.contains_key(&key_b));
        assert!(
            server
                .acknowledge_outbound_chunk(&sibling_b_receipt, now)
                .expect("source B progresses independently after source A completes")
        );
        assert!(!server.outbound.contains_key(&key_b));
        assert!(server.outbound_order.is_empty());
    }
}

#[test]
fn later_delivery_during_materialization_keeps_exact_authorized_route() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"pending delivery hub"));
    let admitted_route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&admitted_route), now);

    let later_route = routes
        .redeliver(&admitted_route)
        .expect("mint later delivery while local work is pending");
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&later_route), &local_peer, now)
            .expect("coalesce the later delivery into pending work"),
        ServerRequestAdmission::Existing
    ));
    let key = (requester.clone(), request.request_id);
    let source = ServerRequestSource::Authenticated(admitted_route.source_key());
    let attempt = &server.server_request_gates[&key].attempts[&source];
    assert!(attempt.materialization_authorized);
    assert!(
        attempt
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&admitted_route))
    );
    assert!(
        attempt
            .authorized_materialization_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&admitted_route))
    );
    let authorized_route = attempt
        .authorized_materialization_route
        .clone()
        .expect("authorized route");
    enqueue_test_response(&mut server, request, Some(admitted_route), vec![0x7A], now);
    let post = drain_one(&mut server, now);
    assert!(matches!(
        &post,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&authorized_route)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.chunk_index == 0 && chunk.bytes.as_slice() == [0x7A])
    ));
    assert!(acknowledge_reply_chunk(&mut server, &post, now));
    assert!(server.outbound.is_empty());
}

#[test]
fn writable_reconnect_during_materialization_keeps_exact_authorized_tenure() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"materialization reconnect hub"));
    let admitted_route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&admitted_route), now);
    let reconnected = routes.mint(requester.clone());
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&reconnected), &local_peer, now)
            .expect("new tenure coalesces behind the already-running materialization"),
        ServerRequestAdmission::Existing
    ));
    let key = (requester.clone(), request.request_id);
    let source = ServerRequestSource::Authenticated(reconnected.source_key());
    let attempt = &server.server_request_gates[&key].attempts[&source];
    assert_eq!(attempt.cursor, ServerResponseCursor::Pending(0));
    assert!(attempt.materialization_authorized);
    assert!(
        attempt
            .authorized_materialization_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&admitted_route))
    );
    assert!(
        attempt
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&admitted_route))
    );
    enqueue_test_response(
        &mut server,
        request,
        Some(admitted_route.clone()),
        vec![0x6C],
        now,
    );
    let post = drain_one(&mut server, now);
    assert!(matches!(
        &post,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&admitted_route)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk)
                if chunk.chunk_index == 0 && chunk.bytes.as_slice() == [0x6C])
    ));
    assert!(acknowledge_reply_chunk(&mut server, &post, now));
}

#[test]
fn equal_sequence_with_different_semantic_identity_is_rejected_before_materialization() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, None, now);
    let mut conflicting = request;
    conflicting.reference_digest = Hash::new(b"conflicting sidecar reference");
    conflicting.bind_canonical_request_id();
    assert!(matches!(
        server.admit_server_request(&requester, &conflicting, None, &local_peer, now,),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    assert_eq!(server.server_request_gates.len(), 1);
}

#[test]
fn request_stream_close_floor_advances_only_over_a_contiguous_terminal_prefix() {
    let mut stream = RequestStreamState::new(stream_epoch(1));
    let (first, first_floor) = stream.allocate().expect("allocate sequence one");
    let (second, second_floor) = stream.allocate().expect("allocate sequence two");
    let (third, third_floor) = stream.allocate().expect("allocate sequence three");
    assert_eq!((first.get(), second.get(), third.get()), (1, 2, 3));
    assert_eq!((first_floor, second_floor, third_floor), (0, 0, 0));

    stream.close(second);
    assert_eq!(stream.closed_through, 0);
    stream.close(first);
    assert_eq!(stream.closed_through, 2);
    stream.close(third);
    assert_eq!(stream.closed_through, 3);
    assert!(stream.open_sequences.is_empty());
}

#[test]
fn authenticated_close_floor_retires_covered_output_and_rejects_replay_or_regression() {
    let (_, requester, _, first, now) = start_session(1, 3);
    let local_peer = first.responder.clone();
    let first_key = (requester.clone(), first.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &first, None, now);
    enqueue_test_response(&mut server, first.clone(), None, vec![0x41], now);
    assert!(server.outbound.contains_key(&first_key));

    let mut second = first.clone();
    second.semantic_sequence = semantic_sequence(2);
    second.closed_through = 1;
    second.bind_canonical_request_id();
    let second_key = (requester.clone(), second.request_id);
    assert_ne!(
        second.request_id, first.request_id,
        "every lifecycle occurrence has a distinct canonical identity"
    );
    admit_materialize(&mut server, &second, None, now);
    assert_eq!(
        server
            .server_streams
            .get(&requester)
            .map(|stream| stream.closed_through),
        Some(1)
    );
    assert!(!server.outbound.contains_key(&first_key));
    assert!(!server.server_request_gates.contains_key(&first_key));
    assert_eq!(
        server.server_request_gates[&second_key]
            .semantic_sequence
            .get(),
        2,
        "the new occurrence owns a distinct exact gate"
    );
    assert!(server.drain_outbound_chunks(usize::MAX, now).is_empty());

    assert!(matches!(
        server.admit_server_request(&requester, &first, None, &local_peer, now),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));

    let mut regressed = second;
    regressed.semantic_sequence = semantic_sequence(3);
    regressed.closed_through = 0;
    regressed.bind_canonical_request_id();
    assert!(matches!(
        server.admit_server_request(&requester, &regressed, None, &local_peer, now),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    assert_eq!(
        server
            .server_streams
            .get(&requester)
            .map(|stream| stream.closed_through),
        Some(1)
    );
}

#[test]
fn same_occurrence_advances_piggybacked_floor_without_rematerializing_current_output() {
    let (_, requester, _, first, now) = start_session(1, 3);
    let responder = first.responder.clone();
    let first_key = (requester.clone(), first.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &first, None, now);
    enqueue_test_response(&mut server, first.clone(), None, vec![0x31], now);

    let mut current = first.clone();
    current.semantic_sequence = semantic_sequence(2);
    current.closed_through = 0;
    current.bind_canonical_request_id();
    let current_key = (requester.clone(), current.request_id);
    admit_materialize(&mut server, &current, None, now);
    enqueue_test_response(&mut server, current.clone(), None, vec![0x32], now);
    let current_chunk = Arc::clone(&server.outbound[&current_key].chunks[0]);
    let current_chunk_ptr = Arc::as_ptr(&current_chunk);
    let current_source = ServerRequestSource::Synthetic(requester.clone());
    let current_attempt = &server.outbound[&current_key].attempts[&current_source];
    let current_attempt_state = (
        current_attempt.next_chunk,
        current_attempt.in_flight_chunk,
        current_attempt.queued,
    );

    let mut advanced = current.clone();
    advanced.closed_through = 1;
    assert_eq!(
        advanced.canonical_request_id(),
        current.request_id,
        "the cumulative close floor is excluded from occurrence identity"
    );
    assert!(matches!(
        server
            .admit_server_request(&requester, &advanced, None, &responder, now)
            .expect("advance the floor on the exact retained occurrence"),
        ServerRequestAdmission::Existing
    ));

    assert!(!server.server_request_gates.contains_key(&first_key));
    assert!(!server.outbound.contains_key(&first_key));
    assert_eq!(
        server.server_streams[&requester].closed_through, 1,
        "the same occurrence advances the authenticated stream floor"
    );
    assert_eq!(
        server.server_request_gates[&current_key].request, advanced,
        "the gate retains the latest whole-message hash and floor"
    );
    assert_eq!(
        server.server_request_gates[&current_key].request_hash,
        HashOf::new(&advanced)
    );
    assert_eq!(server.outbound[&current_key].request, advanced);
    let retained_attempt = &server.outbound[&current_key].attempts[&current_source];
    assert_eq!(
        (
            retained_attempt.next_chunk,
            retained_attempt.in_flight_chunk,
            retained_attempt.queued,
        ),
        current_attempt_state
    );
    assert_eq!(
        Arc::as_ptr(&server.outbound[&current_key].chunks[0]),
        current_chunk_ptr,
        "advancing only the floor must not rematerialize response chunks"
    );
    assert_eq!(
        server.drain_closed_server_prefixes(),
        vec![CertifiedMergeSidecarClosedPrefix {
            requester,
            service_generation: current.service_generation,
            stream_epoch: current.stream_epoch,
            closed_through: 1,
        }]
    );
}

#[test]
fn delayed_same_payload_flush_cannot_advance_the_successor_occurrence() {
    let (_, requester, _, first, now) = start_session(1, 3);
    let hub = peer(b"same-payload delayed flush hub");
    let mut routes =
        NetworkReplyRouteTestFixture::with_source_capacity(hub, DEFAULT_REPLY_SOURCE_CAPACITY);
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &first, Some(&route), now);
    enqueue_test_response(
        &mut server,
        first.clone(),
        Some(route.clone()),
        vec![0x41],
        now,
    );
    let old_post = drain_one(&mut server, now);
    let old_admission = reply_chunk_admission(&old_post);

    let mut successor = first.clone();
    successor.semantic_sequence = semantic_sequence(
        first
            .semantic_sequence
            .get()
            .checked_add(1)
            .expect("test semantic sequence has a successor"),
    );
    successor.closed_through = first.semantic_sequence.get();
    successor.bind_canonical_request_id();
    assert_ne!(successor.request_id, first.request_id);
    admit_materialize(&mut server, &successor, Some(&route), now);
    enqueue_test_response(
        &mut server,
        successor.clone(),
        Some(route.clone()),
        vec![0x41],
        now,
    );
    let successor_post = drain_one(&mut server, now);
    let successor_key = (requester.clone(), successor.request_id);
    let source = ServerRequestSource::Authenticated(route.source_key());
    let before = server.server_request_gates[&successor_key].attempts[&source]
        .pending_flush_chunk
        .clone();

    assert!(
        !server
            .acknowledge_outbound_chunk(&old_admission, now)
            .expect("the covered old occurrence is a consumed no-op")
    );
    let successor_attempt = &server.server_request_gates[&successor_key].attempts[&source];
    assert_eq!(successor_attempt.cursor, ServerResponseCursor::Pending(0));
    assert_eq!(successor_attempt.pending_flush_chunk, before);
    assert!(
        acknowledge_reply_chunk(&mut server, &successor_post, now),
        "only the exact successor flush advances its cursor"
    );
}

#[test]
fn standalone_close_retries_until_exact_ack_then_terminates() {
    let (mut client, requester, _, request, now) = start_session(1, 3);
    let responder = request.responder.clone();
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, None, now);
    client.close_request_sequence(&responder, request.stream_epoch, request.semantic_sequence);

    let close_post = client
        .tick_bounded(&requester, now, 1)
        .expect("schedule standalone close")
        .pop()
        .expect("terminal local work emits a standalone close");
    let CertifiedMergeSidecarMessage::Close(close) = Arc::unwrap_or_clone(close_post.message)
    else {
        panic!("close work must not be encoded as a data request")
    };
    assert_eq!(close_post.peer, responder);
    assert!(close_post.reply_route.is_none());

    let mut reply_routes = NetworkReplyRouteTestFixture::with_source_capacity(
        requester.clone(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
    );
    let reply_route = reply_routes.mint(requester.clone());
    let ack_post = server
        .admit_server_close(&requester, &close, Some(&reply_route), &responder)
        .expect("server applies the authenticated close");
    assert!(
        ack_post
            .reply_route
            .as_ref()
            .is_some_and(|retained| retained.same_delivery(&reply_route))
    );
    assert_eq!(
        server.drain_closed_server_prefixes(),
        vec![CertifiedMergeSidecarClosedPrefix {
            requester: requester.clone(),
            service_generation: request.service_generation,
            stream_epoch: request.stream_epoch,
            closed_through: request.semantic_sequence.get(),
        }]
    );
    let CertifiedMergeSidecarMessage::CloseAck(ack) = Arc::unwrap_or_clone(ack_post.message) else {
        panic!("standalone close must produce an explicit ACK")
    };
    assert!(
        client
            .acknowledge_close(&responder, &ack, &requester)
            .expect("accept exact close ACK")
    );
    assert!(
        client
            .tick_bounded(&requester, now + REQUEST_TIMEOUT, 1)
            .expect("service acknowledged close stream")
            .into_iter()
            .all(|post| !matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Close(_)
            )),
        "an exact ACK terminates local close retry work"
    );

    let duplicate_ack = server
        .admit_server_close(&requester, &close, Some(&reply_route), &responder)
        .expect("an exact close retry remains idempotent");
    assert!(
        duplicate_ack
            .reply_route
            .as_ref()
            .is_some_and(|retained| retained.same_delivery(&reply_route))
    );
    assert!(server.drain_closed_server_prefixes().is_empty());
    let CertifiedMergeSidecarMessage::CloseAck(duplicate_ack) =
        Arc::unwrap_or_clone(duplicate_ack.message)
    else {
        unreachable!("idempotent close returns the same ACK kind")
    };
    assert!(
        !client
            .acknowledge_close(&responder, &duplicate_ack, &requester)
            .expect("duplicate ACK is a harmless no-op")
    );
}

#[test]
fn close_covers_allocated_but_unsent_sequence_after_requester_recovery() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let responder = request.responder.clone();
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, None, now);
    let mut close = CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: request.service_generation,
        stream_epoch: request.stream_epoch,
        closed_through: request
            .semantic_sequence
            .get()
            .checked_add(1)
            .expect("test semantic sequence has a successor"),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: requester.clone(),
        responder: responder.clone(),
    };
    close.bind_canonical_close_id();
    let ack = server
        .admit_server_close(&requester, &close, None, &responder)
        .expect("the authenticated requester owns its crash-recovered close floor");
    assert!(matches!(
        ack.message.as_ref(),
        CertifiedMergeSidecarMessage::CloseAck(ack)
            if ack.service_generation == close.service_generation
                && ack.stream_epoch == close.stream_epoch
                && ack.closed_through == close.closed_through
    ));
    assert_eq!(
        server
            .server_streams
            .get(&requester)
            .map(|stream| (stream.closed_through, stream.highest_sequence)),
        Some((close.closed_through, close.closed_through))
    );
    assert_eq!(
        server
            .pending_server_closures
            .get(&requester)
            .map(|prefix| prefix.closed_through),
        Some(close.closed_through)
    );
    assert!(server.server_request_gates.is_empty());
}

#[test]
fn higher_stream_epoch_atomically_retires_old_output_and_rejects_stale_control() {
    let (_, requester, _, first, now) = start_session(1, 3);
    let responder = first.responder.clone();
    let first_key = (requester.clone(), first.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &first, None, now);
    enqueue_test_response(&mut server, first.clone(), None, vec![0xA1], now);
    assert!(server.outbound.contains_key(&first_key));

    let mut successor = first.clone();
    successor.stream_epoch = successor_stream_epoch(first.stream_epoch);
    successor.semantic_sequence = semantic_sequence(1);
    successor.closed_through = 0;
    successor.bind_canonical_request_id();
    let successor_key = (requester.clone(), successor.request_id);
    assert_ne!(successor.request_id, first.request_id);
    admit_materialize(&mut server, &successor, None, now);
    assert!(!server.server_request_gates.contains_key(&first_key));
    assert!(!server.outbound.contains_key(&first_key));
    assert!(server.server_request_gates.contains_key(&successor_key));
    assert_eq!(
        server.server_streams.get(&requester).copied(),
        Some(ServerStreamState {
            stream_epoch: successor.stream_epoch,
            closed_through: 0,
            highest_sequence: 1,
        })
    );
    assert_eq!(
        server.drain_closed_server_prefixes(),
        vec![CertifiedMergeSidecarClosedPrefix {
            requester: requester.clone(),
            service_generation: first.service_generation,
            stream_epoch: first.stream_epoch,
            closed_through: first.semantic_sequence.get(),
        }]
    );

    let state_before_replay = server.server_streams[&requester];
    assert!(matches!(
        server.admit_server_request(&requester, &first, None, &responder, now),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    let mut stale_close = CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: first.service_generation,
        stream_epoch: first.stream_epoch,
        closed_through: first.semantic_sequence.get(),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: requester.clone(),
        responder: responder.clone(),
    };
    stale_close.bind_canonical_close_id();
    assert!(matches!(
        server.admit_server_close(&requester, &stale_close, None, &responder),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    assert_eq!(server.server_streams[&requester], state_before_replay);
    assert!(server.server_request_gates.contains_key(&successor_key));
    assert!(server.pending_server_closures.is_empty());
}

#[test]
fn higher_stream_epoch_capacity_rejection_is_fail_atomic() {
    let (_, requester, _, first, now) = start_session(1, 3);
    let responder = first.responder.clone();
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &first, None, now);
    enqueue_test_response(&mut server, first.clone(), None, vec![0xB1], now);

    let other_requester = peer(b"epoch capacity unrelated requester");
    let other = routed_server_request(
        &first,
        other_requester.clone(),
        b"epoch capacity unrelated",
        1,
    );
    admit_materialize(&mut server, &other, None, now);
    server.server_request_gate_capacity = 1;

    let mut successor = first.clone();
    successor.stream_epoch = successor_stream_epoch(first.stream_epoch);
    successor.semantic_sequence = semantic_sequence(1);
    successor.closed_through = 0;
    successor.bind_canonical_request_id();
    let old_key = (requester.clone(), first.request_id);
    let unrelated_key = (other_requester, other.request_id);
    assert!(matches!(
        server.admit_server_request(&requester, &successor, None, &responder, now),
        Err(MergeSidecarError::Capacity("server request gate geometry"))
    ));
    assert_eq!(
        server.server_streams[&requester].stream_epoch,
        first.stream_epoch
    );
    assert!(server.server_request_gates.contains_key(&old_key));
    assert!(server.server_request_gates.contains_key(&unrelated_key));
    assert!(server.outbound.contains_key(&old_key));
    assert!(server.pending_server_closures.is_empty());
}

#[test]
fn stale_close_ack_cannot_terminate_a_reallocated_stream_epoch() {
    let requester = peer(b"epoch ACK requester");
    let responder = peer(b"epoch ACK responder");
    let now = Instant::now();
    let mut transport = MergeSidecarTransport::new();
    let (first_epoch, first_sequence, first_floor) = transport
        .allocate_request_sequence(&responder)
        .expect("allocate first stream incarnation");
    assert_eq!((first_sequence.get(), first_floor), (1, 0));
    transport.close_request_sequence(&responder, first_epoch, first_sequence);
    let first_close = transport
        .begin_close(&requester, &responder, now)
        .and_then(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Close(close) => Some(close),
            _ => None,
        })
        .expect("emit first stream close");
    let first_ack = CertifiedMergeSidecarCloseAckV1 {
        version: first_close.version,
        service_generation: first_close.service_generation,
        stream_epoch: first_close.stream_epoch,
        closed_through: first_close.closed_through,
        close_id: first_close.close_id,
        requester: first_close.requester,
        responder: first_close.responder,
    };
    assert!(
        transport
            .acknowledge_close(&responder, &first_ack, &requester)
            .expect("acknowledge and reclaim first stream")
    );
    assert!(!transport.request_streams.contains_key(&responder));

    let (successor_epoch, successor_sequence, successor_floor) = transport
        .allocate_request_sequence(&responder)
        .expect("allocate successor stream incarnation");
    assert_eq!(successor_epoch, successor_stream_epoch(first_epoch));
    assert_eq!((successor_sequence.get(), successor_floor), (1, 0));
    assert!(matches!(
        transport.acknowledge_close(&responder, &first_ack, &requester),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    let successor = &transport.request_streams[&responder];
    assert_eq!(successor.stream_epoch, successor_epoch);
    assert_eq!(
        successor.open_sequences,
        BTreeSet::from([successor_sequence])
    );
    assert_eq!(successor.acknowledged_through, 0);
}

#[test]
fn authenticated_generation_hint_retires_old_attempt_before_reissue() {
    let (mut client, requester, _, first, now) = start_session(1, 1);
    let responder = first.responder.clone();
    let old_epoch = first.stream_epoch;
    let hint = generation_hint_for_request(&first, service_generation(2));

    assert!(
        client
            .acknowledge_generation_hint(&responder, &hint, &requester)
            .expect("apply an exact newer responder fence")
    );
    let stream = &client.request_streams[&responder];
    assert_eq!(stream.service_generation, hint.current_generation);
    assert_eq!(stream.stream_epoch, successor_stream_epoch(old_epoch));
    assert_eq!(stream.next_sequence, 0);
    assert!(stream.open_sequences.is_empty());
    assert!(
        client
            .inbound
            .values()
            .all(|assembly| assembly.current.is_none()),
        "old-generation assembly ownership is retired before retry"
    );

    let retried = client
        .tick_bounded(&requester, now, 1)
        .expect("schedule retry under the durable generation fence")
        .pop()
        .expect("the sole holder is retried immediately");
    let CertifiedMergeSidecarMessage::Request(retried) = Arc::unwrap_or_clone(retried.message)
    else {
        panic!("generation retry must emit a request")
    };
    assert_eq!(retried.service_generation, hint.current_generation);
    assert_eq!(retried.stream_epoch, successor_stream_epoch(old_epoch));
    assert_eq!(retried.semantic_sequence.get(), 1);
    assert_ne!(retried.request_id, first.request_id);

    let stale_chunk = chunks(&first, &[0x51]).remove(0);
    assert_eq!(
        client.ingest_chunk(&responder, stale_chunk, now),
        Err(MergeSidecarError::RequestIdMismatch),
        "the old-generation occurrence must not alias the reissued request identity"
    );
    assert!(
        !client
            .acknowledge_generation_hint(&responder, &hint, &requester)
            .expect("a duplicate older observation is a no-op")
    );

    let wrong_responder = peer(b"forged generation Hint responder");
    assert_eq!(
        client.acknowledge_generation_hint(&wrong_responder, &hint, &requester),
        Err(MergeSidecarError::PeerIdentityMismatch),
        "only the expected authenticated responder may advance its fence"
    );
    let mut forged_id = generation_hint_for_request(&retried, service_generation(3));
    forged_id.hint_id = Hash::new(b"forged generation Hint identity");
    assert_eq!(
        client.acknowledge_generation_hint(&responder, &forged_id, &requester),
        Err(MergeSidecarError::RequestIdMismatch),
        "a self-described but unauthentic Hint identity fails closed"
    );
    let mut uncorrelated = generation_hint_for_request(&retried, service_generation(3));
    uncorrelated.observed_message_hash = Hash::new(b"uncorrelated outstanding sidecar message");
    uncorrelated.bind_canonical_hint_id();
    assert!(
        !client
            .acknowledge_generation_hint(&responder, &uncorrelated, &requester)
            .expect("a canonical Hint must still name exact outstanding work")
    );

    let mut unaffiliated = generation_hint_for_request(&retried, service_generation(3));
    unaffiliated.observed_generation = service_generation(3);
    unaffiliated.bind_canonical_hint_id();
    assert!(
        !client
            .acknowledge_generation_hint(&responder, &unaffiliated, &requester)
            .expect("a Hint for a generation never issued locally is ignored")
    );
    assert_eq!(
        client.request_streams[&responder].service_generation,
        hint.current_generation
    );
}

#[test]
fn stale_close_yields_an_exact_generation_hint_without_allocating_server_state() {
    let (mut client, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    client
        .release_unsent_request(&request)
        .expect("retire the unsent request occurrence");
    let close_post = client
        .begin_close(&requester, &responder, now)
        .expect("emit the cumulative close");
    let CertifiedMergeSidecarMessage::Close(close) = Arc::unwrap_or_clone(close_post.message)
    else {
        panic!("request retirement must emit a Close")
    };

    let mut server = MergeSidecarTransport::new();
    server.server_service_generation = service_generation(2);
    let hub = peer(b"stale Close relay hub");
    let mut reply_routes = NetworkReplyRouteTestFixture::with_source_capacity(
        hub.clone(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
    );
    let reply_route = reply_routes.mint_via(requester.clone(), hub);
    let first_hint_post = server
        .admit_server_close(&requester, &close, Some(&reply_route), &responder)
        .expect("stale Close receives the current responder fence");
    assert!(
        first_hint_post
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&reply_route)),
        "GenerationHint retains the exact authenticated route of its stale Close"
    );
    let CertifiedMergeSidecarMessage::GenerationHint(hint) =
        Arc::unwrap_or_clone(first_hint_post.message)
    else {
        panic!("a stale Close must not receive a CloseAck")
    };
    assert_eq!(hint.observed_generation, close.service_generation);
    assert_eq!(hint.current_generation, service_generation(2));
    assert_eq!(hint.observed_message_hash, HashOf::new(&close).into());
    assert_eq!(hint.hint_id, hint.canonical_hint_id());
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());

    let repeated = server
        .admit_server_close(&requester, &close, Some(&reply_route), &responder)
        .expect("stale Close replay is answered statelessly");
    assert_eq!(
        repeated,
        MergeSidecarPost {
            peer: requester.clone(),
            reply_route: Some(reply_route),
            message: Arc::new(CertifiedMergeSidecarMessage::GenerationHint(hint.clone())),
        }
    );
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());

    let mut unrelated_hash = hint.clone();
    unrelated_hash.observed_message_hash = Hash::new(b"unrelated stale Close");
    unrelated_hash.bind_canonical_hint_id();
    assert!(
        !client
            .acknowledge_generation_hint(&responder, &unrelated_hash, &requester)
            .expect("a canonical but unaffiliated Hint is a no-op")
    );
    assert!(
        client
            .acknowledge_generation_hint(&responder, &hint, &requester)
            .expect("the exact authenticated Close Hint installs the fence")
    );
    let replacement = &client.request_streams[&responder];
    assert_eq!(replacement.service_generation, hint.current_generation);
    assert_eq!(
        replacement.stream_epoch,
        successor_stream_epoch(close.stream_epoch)
    );
    assert_eq!(replacement.next_sequence, 0);
    assert_eq!(replacement.closed_through, 0);
    assert_eq!(replacement.acknowledged_through, 0);
    assert!(replacement.open_sequences.is_empty());
}

#[test]
fn future_service_generation_is_rejected_without_hint_or_server_state() {
    let (_, requester, _, mut request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    request.service_generation = service_generation(2);
    request.bind_canonical_request_id();
    let mut close = CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: request.service_generation,
        stream_epoch: request.stream_epoch,
        closed_through: request.semantic_sequence.get(),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: requester.clone(),
        responder: responder.clone(),
    };
    close.bind_canonical_close_id();
    let mut server = MergeSidecarTransport::new();

    assert!(
        matches!(
            server.admit_server_request(&requester, &request, None, &responder, now),
            Err(MergeSidecarError::UnsolicitedResponse)
        ),
        "a responder must never advertise a lower generation to future-generation traffic"
    );
    assert_eq!(
        server.admit_server_close(&requester, &close, None, &responder),
        Err(MergeSidecarError::UnsolicitedResponse)
    );
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());
    assert!(server.outbound.is_empty());
    assert!(server.pending_server_closures.is_empty());
}

#[test]
fn stale_request_replay_is_stateless_under_an_obstructed_lifecycle_journal() {
    let temp = tempfile::tempdir().expect("temp dir");
    let mut server = default_durable_transport(temp.path());
    let successor_roster = vec![peer(b"stale replay successor roster")];
    server
        .transition_server_service_generation_for_test(&successor_roster)
        .expect("persist the successor responder generation");
    let before = lifecycle_snapshot(&server);
    server.obstruct_lifecycle_journal_temp_for_test();

    let (_, _, _, base_request, now) = start_session(1, 1);
    let responder = base_request.responder.clone();
    let hub = peer(b"stale generation replay hub");
    let mut reply_routes = NetworkReplyRouteTestFixture::with_source_capacity(
        hub.clone(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
    );
    for index in 0..64 {
        let requester = peer(format!("stale generation replay requester {index}").as_bytes());
        let request = routed_server_request(&base_request, requester.clone(), b"stale replay", 1);
        let reply_route = reply_routes.mint_via(requester.clone(), hub.clone());
        let admission = server
            .admit_server_request(&requester, &request, Some(&reply_route), &responder, now)
            .expect("a canonical stale request is a stateless generation probe");
        let ServerRequestAdmission::GenerationHint(post) = admission else {
            panic!("stale generation replay must receive an exact Hint")
        };
        assert!(
            post.reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&reply_route)),
            "each stateless Hint retains the triggering authenticated delivery"
        );
        let CertifiedMergeSidecarMessage::GenerationHint(hint) = post.message.as_ref() else {
            panic!("stale generation replay must not allocate response work")
        };
        assert_eq!(hint.observed_generation, request.service_generation);
        assert_eq!(hint.current_generation, server.server_service_generation);
        assert_eq!(hint.observed_message_hash, HashOf::new(&request).into());
    }
    let synthetic_requester = peer(b"synthetic stale generation replay requester");
    let synthetic_request = routed_server_request(
        &base_request,
        synthetic_requester.clone(),
        b"synthetic stale replay",
        1,
    );
    assert!(matches!(
        server.admit_server_request(
            &synthetic_requester,
            &synthetic_request,
            None,
            &responder,
            now,
        ),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    let synthetic_close = close_for_request(&synthetic_request);
    assert!(matches!(
        server.admit_server_close(&synthetic_requester, &synthetic_close, None, &responder,),
        Err(MergeSidecarError::UnsolicitedResponse)
    ));
    assert_eq!(lifecycle_snapshot(&server), before);
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());
    assert!(server.outbound.is_empty());
    assert!(server.pending_server_closures.is_empty());
}

#[test]
fn generation_rollover_consumes_a_late_writer_flush_without_mutating_the_successor() {
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    let hub = peer(b"generation rollover delayed writer hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub);
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route.clone()),
        vec![0xD7],
        now,
    );
    let old_post = drain_one(&mut server, now);
    let late_flush = reply_chunk_admission(&old_post);
    assert!(routes.retire(&route));
    let mut close = CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: request.service_generation,
        stream_epoch: request.stream_epoch,
        closed_through: request.semantic_sequence.get(),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: requester.clone(),
        responder: responder.clone(),
    };
    close.bind_canonical_close_id();
    server
        .admit_server_close(&requester, &close, None, &responder)
        .expect("terminate the old-generation response before compaction");
    assert_eq!(server.drain_closed_server_prefixes().len(), 1);

    for index in 0..MAX_CERTIFIED_MERGE_SEMANTIC_PEERS - 1 {
        server.server_streams.insert(
            peer(format!("generation rollover terminal requester {index}").as_bytes()),
            ServerStreamState {
                stream_epoch: stream_epoch(1),
                closed_through: 1,
                highest_sequence: 1,
            },
        );
    }
    assert_eq!(
        server.server_streams.len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );

    let successor_requester = peer(b"generation rollover successor requester");
    let mut successor =
        routed_server_request(&request, successor_requester.clone(), b"successor", 1);
    assert!(matches!(
        server.admit_server_request(&successor_requester, &successor, None, &responder, now),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        "a drained prefix is not terminal until exact output confirms cancellation"
    );
    assert_eq!(
        server.server_streams.len(),
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS
    );
    server.confirm_closed_server_prefix_handoff();
    let terminal_predecessor = lifecycle_snapshot(&server);
    assert!(matches!(
        server.admit_server_request(&successor_requester, &successor, None, &responder, now),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&server),
        terminal_predecessor,
        "external terminality alone cannot advance a responder generation"
    );

    let changed_roster = vec![successor_requester.clone()];
    let changed_digest = canonical_merge_sidecar_roster_digest(&changed_roster);
    let mut server = server
        .rehydrate_with_exact_geometry(
            DEFAULT_REPLY_SOURCE_CAPACITY,
            MergeSidecarLimits::defaults(),
            changed_roster.len(),
            changed_digest,
            now,
        )
        .expect("a certified changed roster advances the terminal responder generation");
    let mut successor_routes =
        NetworkReplyRouteTestFixture::new(peer(b"generation rollover successor reply hub"));
    let successor_route = successor_routes.mint(successor_requester.clone());
    let ServerRequestAdmission::GenerationHint(post) = server
        .admit_server_request(
            &successor_requester,
            &successor,
            Some(&successor_route),
            &responder,
            now,
        )
        .expect("the old-generation successor receives the changed-roster fence")
    else {
        panic!("the old-generation successor must receive a Hint")
    };
    let CertifiedMergeSidecarMessage::GenerationHint(hint) = Arc::unwrap_or_clone(post.message)
    else {
        panic!("changed-roster generation rollover must emit a Hint")
    };
    assert_eq!(hint.current_generation, service_generation(2));
    assert!(
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&successor_route))
    );
    assert_eq!(server.server_service_generation, hint.current_generation);
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());
    assert!(server.outbound.is_empty());
    let successor_before_late_flush = lifecycle_snapshot(&server);
    let closures_before_late_flush = server.pending_server_closures.clone();

    assert!(
        !server
            .acknowledge_outbound_chunk(&late_flush, now)
            .expect("a late compacted-generation flush is consumed")
    );
    assert_eq!(lifecycle_snapshot(&server), successor_before_late_flush);
    assert_eq!(server.pending_server_closures, closures_before_late_flush);

    successor.service_generation = hint.current_generation;
    successor.bind_canonical_request_id();
    admit_materialize(&mut server, &successor, None, now);
    let successor_gate = lifecycle_snapshot(&server);
    assert!(
        !server
            .acknowledge_outbound_chunk(&late_flush, now)
            .expect("duplicate late flush remains a consumed no-op")
    );
    assert_eq!(lifecycle_snapshot(&server), successor_gate);
}

#[test]
fn generation_hint_fence_survives_lifecycle_restart() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let requester = peer(b"durable generation Hint requester");
    let reference = reference(1, 1);
    let responder = reference.merge_qc.validator_set[0].clone();
    let block_hash = HashOf::from_untyped_unchecked(Hash::new(b"durable generation block"));
    let now = Instant::now();
    let mut client = durable_transport(temp.path(), limits);
    let post = client
        .defer_block(block_hash, 2, 0, reference, &requester, 1, now)
        .expect("persist the first request occurrence")
        .expect("emit the first request occurrence");
    let CertifiedMergeSidecarMessage::Request(request) = Arc::unwrap_or_clone(post.message) else {
        panic!("durable requester emits a request")
    };
    let hint = generation_hint_for_request(&request, service_generation(2));
    assert!(
        client
            .acknowledge_generation_hint(&responder, &hint, &requester)
            .expect("persist the newer responder fence")
    );
    let replacement_epoch = client.request_streams[&responder].stream_epoch;
    drop(client);

    let restarted = durable_transport(temp.path(), limits);
    let restored = &restarted.request_streams[&responder];
    assert_eq!(restored.service_generation, hint.current_generation);
    assert_eq!(restored.stream_epoch, replacement_epoch);
    assert_eq!(restored.next_sequence, 0);
    assert!(restored.open_sequences.is_empty());
}

#[test]
fn stream_epoch_overflow_rejects_without_allocating_or_reusing_an_epoch() {
    let mut transport = MergeSidecarTransport::new();
    transport.next_stream_epoch = u64::MAX;
    for index in 0..MAX_CERTIFIED_MERGE_SEMANTIC_PEERS {
        transport.request_streams.insert(
            peer(format!("epoch overflow retained responder {index}").as_bytes()),
            RequestStreamState::new(stream_epoch(
                u64::try_from(index).expect("bounded index fits u64") + 1,
            )),
        );
    }
    let before = lifecycle_snapshot(&transport);
    let responder = peer(b"epoch overflow responder");
    assert!(matches!(
        transport.allocate_request_sequence(&responder),
        Err(MergeSidecarError::Capacity(
            "semantic stream epoch exhausted"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&transport),
        before,
        "checked epoch exhaustion must precede every reclamation mutation"
    );
}

#[test]
fn service_generation_overflow_rejects_without_compacting_server_state() {
    let mut server = MergeSidecarTransport::new();
    server.server_service_generation = service_generation(u64::MAX);
    for index in 0..MAX_CERTIFIED_MERGE_SEMANTIC_PEERS {
        server.server_streams.insert(
            peer(format!("generation overflow requester {index}").as_bytes()),
            ServerStreamState {
                stream_epoch: stream_epoch(1),
                closed_through: 1,
                highest_sequence: 1,
            },
        );
    }
    let before = lifecycle_snapshot(&server);
    let changed_roster = vec![peer(b"generation overflow changed roster")];
    assert!(matches!(
        server.transition_server_service_generation(
            changed_roster.len(),
            canonical_merge_sidecar_roster_digest(&changed_roster),
        ),
        Err(MergeSidecarError::Capacity(
            "server service generation exhausted"
        ))
    ));
    assert_eq!(lifecycle_snapshot(&server), before);
    assert!(server.pending_server_closures.is_empty());
}

#[test]
fn full_server_table_never_advances_generation_without_a_changed_roster() {
    let (_, first_requester, _, first, now) = start_session(1, 1);
    let responder = first.responder.clone();
    let limits = MergeSidecarLimits::defaults();
    let roster_digest =
        canonical_merge_sidecar_roster_digest(std::slice::from_ref(&first_requester));
    let mut server = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        DEFAULT_REPLY_SOURCE_CAPACITY,
        limits,
        1,
        roster_digest.clone(),
    )
    .expect("construct a one-requester responder table");
    admit_materialize(&mut server, &first, None, now);

    let extra_requester = peer(b"active full-table extra requester");
    let extra = routed_server_request(
        &first,
        extra_requester.clone(),
        b"active full-table extra request",
        1,
    );
    let reply_hub = peer(b"full-table extra requester reply hub");
    let mut reply_routes = NetworkReplyRouteTestFixture::with_source_capacity(
        reply_hub.clone(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
    );
    let extra_reply_route = reply_routes.mint_via(extra_requester.clone(), reply_hub);
    let active_snapshot = lifecycle_snapshot(&server);
    assert!(matches!(
        server.admit_server_request(
            &extra_requester,
            &extra,
            Some(&extra_reply_route),
            &responder,
            now,
        ),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&server),
        active_snapshot,
        "active exhaustion must not clear a gate, advance generation, or alter geometry"
    );
    assert!(server.pending_server_closures.is_empty());

    let mut close = CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: first.service_generation,
        stream_epoch: first.stream_epoch,
        closed_through: first.semantic_sequence.get(),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: first_requester.clone(),
        responder: responder.clone(),
    };
    close.bind_canonical_close_id();
    server
        .admit_server_close(&first_requester, &close, None, &responder)
        .expect("terminate the only predecessor stream");
    assert_eq!(server.drain_closed_server_prefixes().len(), 1);
    server.confirm_closed_server_prefix_handoff();
    assert!(server.server_generation_is_terminal());

    let terminal_snapshot = lifecycle_snapshot(&server);
    assert!(matches!(
        server.admit_server_request(
            &extra_requester,
            &extra,
            Some(&extra_reply_route),
            &responder,
            now,
        ),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&server),
        terminal_snapshot,
        "terminal exhaustion must not clear streams or advance the responder generation"
    );
    assert!(matches!(
        server.transition_server_service_generation(1, roster_digest),
        Err(MergeSidecarError::Capacity(
            "server service generation requires a changed roster identity"
        ))
    ));
    assert_eq!(
        lifecycle_snapshot(&server),
        terminal_snapshot,
        "even an explicit same-roster transition is fail-atomic"
    );

    let changed_roster = vec![extra_requester.clone()];
    let changed_digest = canonical_merge_sidecar_roster_digest(&changed_roster);
    let mut server = server
        .rehydrate_with_exact_geometry(
            DEFAULT_REPLY_SOURCE_CAPACITY,
            limits,
            changed_roster.len(),
            changed_digest,
            now,
        )
        .expect("a certified changed roster advances the terminal responder generation");
    assert_eq!(server.server_service_generation, service_generation(2));
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());

    let ServerRequestAdmission::GenerationHint(post) = server
        .admit_server_request(
            &extra_requester,
            &extra,
            Some(&extra_reply_route),
            &responder,
            now,
        )
        .expect("old-generation traffic receives the changed-roster fence")
    else {
        panic!("changed-roster stale traffic must receive a GenerationHint")
    };
    assert!(
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&extra_reply_route)),
        "the changed-roster fence retains the triggering authenticated route"
    );
    let CertifiedMergeSidecarMessage::GenerationHint(hint) = Arc::unwrap_or_clone(post.message)
    else {
        panic!("changed-roster stale traffic emits a GenerationHint")
    };
    assert_eq!(
        hint.observed_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(hint.current_generation, service_generation(2));
    assert_eq!(hint.observed_message_hash, HashOf::new(&extra).into());
    assert_eq!(hint.hint_id, hint.canonical_hint_id());
    assert_eq!(server.server_service_generation, service_generation(2));
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
}

#[test]
fn rejected_request_does_not_consume_server_stream_state() {
    let (_, requester, _, mut request, now) = start_session(1, 3);
    let local_peer = request.responder.clone();
    request.semantic_sequence = semantic_sequence(
        u64::try_from(MAX_INBOUND_SESSIONS_PER_PEER).expect("bounded test geometry") + 1,
    );
    request.bind_canonical_request_id();
    let mut server = MergeSidecarTransport::new();
    assert!(matches!(
        server.admit_server_request(&requester, &request, None, &local_peer, now),
        Err(MergeSidecarError::Capacity(
            "semantic request forward window"
        ))
    ));
    assert!(!server.server_streams.contains_key(&requester));
    assert!(server.server_request_gates.is_empty());
}

#[test]
fn transient_materialization_release_keeps_exact_retry() {
    let (_, requester, _, request, now) = start_session(1, 3);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, None, now);
    server.cancel_unmaterialized_server_request(&requester, &request);
    let parked = server
        .server_request_gates
        .values()
        .next()
        .and_then(|gate| gate.attempts.values().next())
        .expect("transient pressure retains one bounded retryable attempt");
    assert!(!parked.materialization_authorized);
    assert!(parked.materialization_retryable);
    admit_materialize(&mut server, &request, None, now);
}

#[test]
fn inactive_outbound_reclamation_releases_bytes_and_preserves_exact_cursor() {
    let response_len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, mut request, now) = start_session(1, 1);
    request.encoded_len = u64::try_from(response_len).expect("bounded response length");
    request.bind_canonical_request_id();
    let _responder = request.responder.clone();
    let hub = peer(b"inactive reclamation hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub);
    let route = routes.mint(requester.clone());
    let source = ServerRequestSource::Authenticated(route.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request,
        Some(route.clone()),
        vec![0xA7; response_len],
        now,
    );
    let emitted = server.drain_outbound_chunks(1, now);
    assert_eq!(emitted.len(), 1);
    let gate_attempt = &server.server_request_gates[&key].attempts[&source];
    let cursor_before = gate_attempt.cursor;
    let pending_before = gate_attempt
        .pending_flush_chunk
        .clone()
        .expect("drain publishes the exact pending chunk marker");
    assert_eq!(server.retained_outbound_attempt_count_for_test(), 1);
    assert_eq!(
        server.retained_outbound_bytes_for_test(),
        response_len,
        "shared bytes are charged once"
    );

    assert!(routes.retire(&route));
    assert_eq!(
        server
            .reclaim_inactive_outbound_attempts(now)
            .expect("durably reclaim inactive output"),
        1
    );
    assert_eq!(server.retained_outbound_attempt_count_for_test(), 0);
    assert_eq!(server.retained_outbound_bytes_for_test(), 0);
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    let retained = &server.server_request_gates[&key].attempts[&source];
    assert_eq!(retained.cursor, cursor_before);
    assert_eq!(
        retained.pending_flush_chunk.as_ref(),
        Some(&pending_before),
        "reclamation retains the exact late-receipt/rematerialization witness"
    );
    assert!(retained.materialization_retryable);
    assert!(!retained.materialization_authorized);
}

#[test]
fn reply_unwritable_route_parks_inflight_materialization_without_bytes() {
    let (_, requester, _, request, now) = start_session(1, 1);
    let _responder = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"unwritable materialization hub"));
    let route = routes.mint(requester.clone());
    let source = ServerRequestSource::Authenticated(route.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    assert!(routes.mark_reply_unwritable_while_delivery_active(&route));
    assert!(route.is_active());
    assert!(!route.is_reply_writable());

    assert!(matches!(
        server.enqueue_response(request.clone(), Some(route), vec![0xA1], now),
        Err(MergeSidecarError::Capacity("outbound response budget"))
    ));
    let parked = &server.server_request_gates[&key].attempts[&source];
    assert!(!parked.materialization_authorized);
    assert!(parked.authorized_materialization_route.is_none());
    assert!(parked.materialization_retryable);
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    assert_eq!(server.retained_outbound_attempt_count_for_test(), 0);
    assert_eq!(server.retained_outbound_bytes_for_test(), 0);
    assert!(
        server
            .next_server_request_materialization(now)
            .expect("prune an unwritable materialization route")
            .is_none(),
        "an active inbound capability cannot authorize an obsolete reply writer"
    );

    let reconnected = routes.mint(requester.clone());
    admit_materialize(&mut server, &request, Some(&reconnected), now);
}

#[test]
fn reply_unwritable_reclamation_applies_a_late_exact_flush_once() {
    let response_len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, mut request, now) = start_session(1, 1);
    request.encoded_len = u64::try_from(response_len).expect("bounded response length");
    request.bind_canonical_request_id();
    let _responder = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"unwritable late-flush hub"));
    let route = routes.mint(requester.clone());
    let source = ServerRequestSource::Authenticated(route.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request,
        Some(route.clone()),
        vec![0xB2; response_len],
        now,
    );
    let first = drain_one(&mut server, now);
    assert!(acknowledge_reply_chunk(&mut server, &first, now));
    let old_writer_post = drain_one(&mut server, now);
    let late_exact_flush = reply_chunk_admission(&old_writer_post);
    let pending_before = server.server_request_gates[&key].attempts[&source]
        .pending_flush_chunk
        .clone()
        .expect("retain the chunk-one flush witness");

    assert!(routes.mark_reply_unwritable_while_delivery_active(&route));
    assert!(route.is_active());
    assert!(!route.is_reply_writable());
    assert_eq!(
        server
            .reclaim_inactive_outbound_attempts(now)
            .expect("reclaim the obsolete reply writer"),
        1
    );
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    assert_eq!(server.retained_outbound_bytes_for_test(), 0);
    let retained = &server.server_request_gates[&key].attempts[&source];
    assert_eq!(retained.cursor, ServerResponseCursor::Pending(1));
    assert_eq!(retained.pending_flush_chunk.as_ref(), Some(&pending_before));

    assert!(
        server
            .acknowledge_outbound_chunk(&late_exact_flush, now)
            .expect("a flush published before writer timeout advances once")
    );
    let after_exact_flush = lifecycle_snapshot(&server);
    assert_eq!(
        server.server_request_gates[&key].attempts[&source].cursor,
        ServerResponseCursor::Complete
    );
    assert!(
        server.server_request_gates[&key].attempts[&source]
            .pending_flush_chunk
            .is_none()
    );
    assert!(
        !server
            .acknowledge_outbound_chunk(&late_exact_flush, now)
            .expect("the same late flush is consumed only once")
    );
    assert_eq!(
        lifecycle_snapshot(&server),
        after_exact_flush,
        "a delayed or duplicated worker callback cannot falsely advance twice"
    );
}

#[test]
fn reply_unwritable_reclamation_persists_pending_cursor_across_restart() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, requester, _, request, now) = start_session(1, 1);
    let _responder = request.responder.clone();
    let hub = peer(b"durable unwritable cursor hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub.clone());
    let route = routes.mint(requester.clone());
    let key = (requester.clone(), request.request_id);
    let mut server = default_durable_transport(temp.path());
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(&mut server, request, Some(route.clone()), vec![0xC3], now);
    let old_writer_post = drain_one_durable(&mut server, now);
    let late_process_local_flush = reply_chunk_admission(&old_writer_post);
    let pending = ServerPendingChunkIdentity::from_message(&old_writer_post.message)
        .expect("response post retains its pending identity");

    assert!(routes.mark_reply_unwritable_while_delivery_active(&route));
    assert_eq!(
        server
            .reclaim_inactive_outbound_attempts(now)
            .expect("persist reclamation of the obsolete writer"),
        1
    );
    assert!(server.outbound.is_empty());
    drop(server);

    let mut restarted = default_durable_transport(temp.path());
    let recovered_source = ServerRequestSource::RecoveredAuthenticated(hub);
    let recovered = &restarted.server_request_gates[&key].attempts[&recovered_source];
    assert_eq!(recovered.cursor, ServerResponseCursor::Pending(0));
    assert_eq!(recovered.pending_flush_chunk.as_ref(), Some(&pending));
    assert!(restarted.outbound.is_empty());
    let before_late_process_local_flush = lifecycle_snapshot(&restarted);
    assert!(
        !restarted
            .acknowledge_outbound_chunk(&late_process_local_flush, now)
            .expect("a pre-restart process-local source cannot claim recovered state")
    );
    assert_eq!(
        lifecycle_snapshot(&restarted),
        before_late_process_local_flush
    );
}

#[test]
fn reply_unwritable_routes_do_not_block_roster_transition() {
    let (_, _, _, base, now) = start_session(1, 1);
    let responder = base.responder.clone();
    let output_requester = peer(b"unwritable transition output requester");
    let authorized_requester = peer(b"unwritable transition authorized requester");
    let replacement = peer(b"unwritable transition replacement requester");
    let old_roster = vec![output_requester.clone(), authorized_requester.clone()];
    let new_roster = vec![output_requester.clone(), replacement];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let output_request = routed_server_request(
        &base,
        output_requester.clone(),
        b"unwritable transition output",
        1,
    );
    let authorized_request = routed_server_request(
        &base,
        authorized_requester.clone(),
        b"unwritable transition authorization",
        1,
    );
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(
        peer(b"unwritable transition hub"),
        source_capacity,
    );
    let output_route = routes.mint(output_requester.clone());
    let authorized_route = routes.mint(authorized_requester.clone());
    let mut server = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        old_roster.len(),
        old_digest,
    )
    .expect("construct the old roster");
    admit_materialize(&mut server, &output_request, Some(&output_route), now);
    enqueue_test_response(
        &mut server,
        output_request.clone(),
        Some(output_route.clone()),
        vec![0xD4],
        now,
    );
    let old_writer_post = drain_one(&mut server, now);
    let late_old_flush = reply_chunk_admission(&old_writer_post);
    admit_materialize(
        &mut server,
        &authorized_request,
        Some(&authorized_route),
        now,
    );
    assert!(
        !server.server_generation_is_terminal(),
        "the old roster still owns both response bytes and lookup authority"
    );
    assert!(routes.mark_reply_unwritable_while_delivery_active(&output_route));
    assert!(routes.mark_reply_unwritable_while_delivery_active(&authorized_route));
    assert!(output_route.is_active() && !output_route.is_reply_writable());
    assert!(authorized_route.is_active() && !authorized_route.is_reply_writable());
    assert!(
        !server.server_generation_is_terminal(),
        "writability pruning, not the timeout callback, releases retained authority"
    );
    assert!(matches!(
        server.transition_server_service_generation(new_roster.len(), new_digest.clone(),),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    for (requester, request) in [
        (&output_requester, &output_request),
        (&authorized_requester, &authorized_request),
    ] {
        let close = close_for_request(request);
        server
            .admit_server_close(requester, &close, None, &responder)
            .expect("the authenticated close terminally releases unwritable ownership");
    }
    assert_eq!(server.drain_closed_server_prefixes().len(), 2);
    server.confirm_closed_server_prefix_handoff();

    let mut transitioned = server
        .rehydrate_with_exact_geometry(source_capacity, limits, new_roster.len(), new_digest, now)
        .expect("closed unwritable ownership permits the roster transition");
    assert_eq!(
        transitioned.server_service_generation,
        service_generation(2)
    );
    assert!(transitioned.server_streams.is_empty());
    assert!(transitioned.server_request_gates.is_empty());
    assert!(transitioned.outbound.is_empty());
    assert!(transitioned.outbound_order.is_empty());
    assert_eq!(transitioned.retained_outbound_bytes_for_test(), 0);
    assert_eq!(transitioned.drain_closed_server_prefixes().len(), 2);
    let successor = lifecycle_snapshot(&transitioned);
    assert!(
        !transitioned
            .acknowledge_outbound_chunk(&late_old_flush, now)
            .expect("a compacted old-roster flush is a consumed no-op")
    );
    assert_eq!(lifecycle_snapshot(&transitioned), successor);
}

#[test]
fn materialization_scheduler_round_robins_requesters_without_starvation() {
    let (_, _, _, base, now) = start_session(1, 1);
    let responder = base.responder.clone();
    let first_requester = peer(b"fair materialization requester a");
    let second_requester = peer(b"fair materialization requester b");
    let hub = peer(b"fair materialization hub");
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(hub, 1);
    let mut server = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        1,
        MergeSidecarLimits::defaults(),
        2,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("bounded fair materialization geometry");
    for requester in [&first_requester, &second_requester] {
        let request =
            routed_server_request(&base, requester.clone(), b"fair materialization request", 1);
        let route = routes.mint(requester.clone());
        server
            .admit_server_request(requester, &request, Some(&route), &responder, now)
            .expect("queue one requester gate");
        let selected = next_materialization(&mut server, now);
        server.cancel_unmaterialized_server_request(&selected.requester, &selected.request);
    }

    let mut selected_requesters = Vec::new();
    for _ in 0..6 {
        let selected = next_materialization(&mut server, now);
        selected_requesters.push(selected.requester.clone());
        server.cancel_unmaterialized_server_request(&selected.requester, &selected.request);
    }
    for pair in selected_requesters.windows(2) {
        assert_ne!(
            pair[0], pair[1],
            "a requester with a retryable gate cannot take consecutive turns"
        );
    }
    assert_eq!(
        selected_requesters
            .iter()
            .filter(|requester| **requester == first_requester)
            .count(),
        3
    );
    assert_eq!(
        selected_requesters
            .iter()
            .filter(|requester| **requester == second_requester)
            .count(),
        3
    );
}

#[test]
fn materialization_scheduler_chooses_lowest_occurrence_within_requester() {
    let (_, requester, _, base, now) = start_session(1, 1);
    let _responder = base.responder.clone();
    let mut server = MergeSidecarTransport::new();
    let mut higher = base.clone();
    higher.semantic_sequence = semantic_sequence(2);
    higher.bind_canonical_request_id();
    admit_materialize(&mut server, &higher, None, now);
    server.cancel_unmaterialized_server_request(&requester, &higher);

    let lower = base;
    admit_materialize(&mut server, &lower, None, now);
    let selected = next_materialization(&mut server, now);
    assert_eq!(selected.request.semantic_sequence.get(), 1);
    server
        .retire_unmaterialized_server_request(&requester, &selected.request)
        .expect("retire the terminal lower occurrence");
    let successor = next_materialization(&mut server, now);
    assert_eq!(successor.request.semantic_sequence.get(), 2);
}

#[test]
fn lifecycle_v3_roundtrip_and_restore_enforce_gate_and_attempt_bounds_separately() {
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    let source_capacity = 2;
    let hub_a = peer(b"lifecycle split bound hub a");
    let hub_b = peer(b"lifecycle split bound hub b");
    let mut routes =
        NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), source_capacity);
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let limits = MergeSidecarLimits::defaults();
    let mut server = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        1,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("bounded lifecycle split geometry");
    admit_materialize(&mut server, &request, Some(&route_a), now);
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route_b), &responder, now)
            .expect("attach second durable source"),
        ServerRequestAdmission::Existing
    ));
    let selected = next_materialization(&mut server, now);
    server.cancel_unmaterialized_server_request(&selected.requester, &selected.request);
    let selected = next_materialization(&mut server, now);
    server.cancel_unmaterialized_server_request(&selected.requester, &selected.request);
    let snapshot = lifecycle_snapshot(&server);
    assert_eq!(snapshot.payload.server_request_gates.len(), 1);
    assert_eq!(snapshot.payload.server_request_gates[0].attempts.len(), 2);
    assert_eq!(
        snapshot.payload.materialization_requester_cursor,
        Some(requester.clone())
    );

    let mut restored = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        1,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("matching restore geometry");
    restored
        .restore_lifecycle_snapshot(snapshot.clone(), now)
        .expect("roundtrip valid V3 snapshot");
    assert_eq!(lifecycle_snapshot(&restored), snapshot);

    let mut gate_limited = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        1,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("gate-bound restore target");
    gate_limited.server_request_gate_capacity = 0;
    let mut over_gate = snapshot.payload.clone();
    over_gate.geometry.server_request_gate_capacity = 0;
    assert!(matches!(
        gate_limited
            .restore_lifecycle_snapshot(MergeSidecarLifecycleSnapshotV3::new(over_gate), now),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("unsupported lifecycle journal version or geometry drift")
    ));

    let mut attempt_limited = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        1,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("attempt-bound restore target");
    attempt_limited.server_request_attempt_capacity = 1;
    let mut over_attempt = snapshot.payload;
    over_attempt.geometry.server_request_attempt_capacity = 1;
    assert!(matches!(
        attempt_limited.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(over_attempt),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("unsupported lifecycle journal version or geometry drift")
    ));
}
