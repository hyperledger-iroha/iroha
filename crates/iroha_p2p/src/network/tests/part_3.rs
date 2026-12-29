struct ExactReplyActorFixture {
    network: NetworkBase<DeferredProgressMsg, ChaCha20Poly1305>,
    handle: NetworkBaseHandle<DeferredProgressMsg, ChaCha20Poly1305>,
    peer_receivers: crate::peer::handles::TestPeerHandleReceivers<WireMessage<DeferredProgressMsg>>,
    delivery_peer: PeerId,
    connection_id: ConnectionId,
    retained_tenure: Option<Arc<ReliableReplyRouteTenure>>,
    route: NetworkReplyRoute,
    completion: NetworkReplyFlushAck,
    admitted: AdmittedNetworkMessage<DeferredProgressMsg>,
}

#[derive(Clone, Copy)]
enum ExactReplyActorAdmission {
    Normal,
    Attempt(u8),
    Prefill(u8),
}

fn exact_reply_actor_fixture(
    peer_addr: SocketAddr,
    connection_id: ConnectionId,
    connection_ordinal: u128,
    delivery_ordinal: u128,
    payload: u8,
    retain_tenure: bool,
) -> Option<ExactReplyActorFixture> {
    exact_reply_actor_fixture_with_admission(
        peer_addr,
        connection_id,
        connection_ordinal,
        delivery_ordinal,
        payload,
        retain_tenure,
        ExactReplyActorAdmission::Normal,
    )
}

fn exact_reply_actor_fixture_with_admission(
    peer_addr: SocketAddr,
    connection_id: ConnectionId,
    connection_ordinal: u128,
    delivery_ordinal: u128,
    payload: u8,
    retain_tenure: bool,
    admission: ExactReplyActorAdmission,
) -> Option<ExactReplyActorFixture> {
    let mut network = bare_network_with::<DeferredProgressMsg>()?;
    let (mut handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    handle.reply_route_owner = Arc::clone(&network.reply_route_owner);

    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let (peer_handle, peer_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DeferredProgressMsg>>(1);
    if let ExactReplyActorAdmission::Prefill(prefill) = admission {
        peer_handle
            .post(RelayMessage::new(
                network.self_id.clone(),
                RelayTarget::Direct(semantic_target.clone()),
                DEFAULT_RELAY_TTL,
                Priority::High,
                DeferredProgressMsg::Lane(prefill),
            ))
            .expect("prefill the cap-one peer-writer queue");
    }
    insert_ref_peer(
        &mut network,
        delivery_peer.clone(),
        peer_addr,
        connection_id,
        peer_handle,
        true,
    );
    let tenure = test_reply_tenure(
        &network.reply_route_owner,
        delivery_peer.clone(),
        connection_id,
        connection_ordinal,
    );
    assert!(
        network
            .reply_route_tenures
            .insert(connection_id, Arc::clone(&tenure))
            .is_none()
    );
    let retained_tenure = retain_tenure.then(|| Arc::clone(&tenure));
    let route = NetworkReplyRoute::new(semantic_target.clone(), tenure, delivery_ordinal);
    let post = Post {
        data: DeferredProgressMsg::Lane(payload),
        peer_id: semantic_target,
        priority: Priority::High,
    };
    let completion = match admission {
        ExactReplyActorAdmission::Attempt(attempt) => handle
            .post_reply_recoverable_with_flush_ack_at_attempt(post, &route, None, attempt)
            .expect("adaptive retry enters actor ownership")
            .expect("adaptive retry returns one completion"),
        ExactReplyActorAdmission::Normal | ExactReplyActorAdmission::Prefill(_) => handle
            .post_reply_recoverable_with_flush_ack(post, &route, None)
            .expect("reply enters actor ownership")
            .expect("new reply admission returns one completion"),
    };
    let admitted = progress_rx.try_recv().expect("admitted reply actor item");

    Some(ExactReplyActorFixture {
        network,
        handle,
        peer_receivers,
        delivery_peer,
        connection_id,
        retained_tenure,
        route,
        completion,
        admitted,
    })
}

#[test]
fn deferred_safety_and_progress_share_one_exact_peer_cap_without_eviction() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let frame = || {
        RelayMessage::new(
            peer_id.clone(),
            RelayTarget::Direct(peer_id.clone()),
            DEFAULT_RELAY_TTL,
            Priority::High,
            DummyMsg,
        )
    };
    let frame_bytes = crate::frame_queue_charge(
        crate::peer::checked_data_message_wire_len(&frame()).expect("count deferred-frame fixture"),
    )
    .expect("deferred fixture stream charge");
    let byte_cap = frame_bytes.checked_mul(2).expect("small fixture cap");
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new(8, byte_cap, Duration::from_secs(1));

    assert!(
        queue
            .enqueue(
                peer_id.clone(),
                frame(),
                message::Topic::ConsensusSafety,
                Some(1),
                now,
            )
            .enqueued
    );
    assert!(
        queue
            .enqueue(
                peer_id.clone(),
                frame(),
                message::Topic::BlockSync,
                Some(2),
                now + Duration::from_millis(1),
            )
            .enqueued
    );
    let replacement = queue.enqueue(
        peer_id.clone(),
        frame(),
        message::Topic::BlockSync,
        Some(3),
        now + Duration::from_millis(2),
    );
    assert!(!replacement.enqueued);
    assert_eq!(replacement.overflow, 1);
    assert_eq!(queue.safety_by_peer[&peer_id].len(), 1);
    assert_eq!(queue.by_peer[&peer_id].len(), 1);

    let safety_replacement = queue.enqueue(
        peer_id.clone(),
        frame(),
        message::Topic::ConsensusSafety,
        Some(4),
        now + Duration::from_millis(3),
    );
    assert!(!safety_replacement.enqueued);
    assert_eq!(safety_replacement.overflow, 1);
    assert_eq!(queue.by_peer[&peer_id].len(), 1);
    assert_eq!(queue.safety_by_peer[&peer_id].len(), 1);

    let (queued, expired) = queue.take_peer(&peer_id, now + Duration::from_millis(4));
    assert_eq!(expired, 0);
    assert_eq!(
        DeferredPeerFrameQueue::retained_wire_bytes(&queued),
        Some(byte_cap)
    );
    assert_eq!(
        queued
            .iter()
            .map(|entry| entry.bound_connection_id)
            .collect::<Vec<_>>(),
        vec![Some(1), Some(2)]
    );
}

#[test]
fn deferred_total_cap_rejects_cross_peer_ordinary_overflow_without_eviction() {
    let _guard = deferred_send_test_guard();
    let peers: Vec<_> = (0..3)
        .map(|_| PeerId::from(KeyPair::random().public_key().clone()))
        .collect();
    let origin = PeerId::from(KeyPair::random().public_key().clone());
    let target = peers[0].clone();
    let frame = || {
        RelayMessage::new(
            origin.clone(),
            RelayTarget::Direct(target.clone()),
            DEFAULT_RELAY_TTL,
            Priority::Low,
            DummyMsg,
        )
    };
    let frame_bytes = crate::frame_queue_charge(
        crate::peer::checked_data_message_wire_len(&frame()).expect("count deferred fixture"),
    )
    .expect("deferred stream charge");
    let total = frame_bytes.checked_mul(2).expect("small fixture total");
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new_with_total(
        8,
        usize::MAX,
        total,
        0,
        crate::frame_queue_charge(0).expect("default frame overhead"),
        Duration::from_secs(1),
    )
    .expect("valid aggregate deferred geometry");
    let now = tokio::time::Instant::now();

    for (index, peer) in peers[..2].iter().enumerate() {
        let outcome = queue.enqueue(
            peer.clone(),
            frame(),
            message::Topic::Other,
            Some(u64::try_from(index).expect("small index")),
            now + Duration::from_millis(u64::try_from(index).expect("small index")),
        );
        assert!(outcome.enqueued);
        assert_eq!(outcome.overflow, 0);
    }

    let overflow = queue.enqueue(
        peers[2].clone(),
        frame(),
        message::Topic::Other,
        Some(2),
        now + Duration::from_millis(2),
    );
    assert_eq!(
        overflow,
        DeferredEnqueueOutcome {
            expired: 0,
            overflow: 1,
            enqueued: false,
        }
    );

    assert!(queue.by_peer.contains_key(&peers[0]));
    assert!(queue.by_peer.contains_key(&peers[1]));
    assert!(!queue.by_peer.contains_key(&peers[2]));
    assert_eq!(queue.aggregate_budget.retained_total(), total);
    assert_eq!(queue.aggregate_budget.retained_ordinary(), total);
}

#[test]
fn deferred_total_safety_reserve_is_additive_and_disjoint_from_progress() {
    let _guard = deferred_send_test_guard();
    let peers: Vec<_> = (0..7)
        .map(|_| PeerId::from(KeyPair::random().public_key().clone()))
        .collect();
    let origin = PeerId::from(KeyPair::random().public_key().clone());
    let target = peers[0].clone();
    let frame = || {
        RelayMessage::new(
            origin.clone(),
            RelayTarget::Direct(target.clone()),
            DEFAULT_RELAY_TTL,
            Priority::High,
            DummyMsg,
        )
    };
    let frame_bytes = crate::frame_queue_charge(
        crate::peer::checked_data_message_wire_len(&frame()).expect("count deferred fixture"),
    )
    .expect("deferred stream charge");
    let total = frame_bytes.checked_mul(3).expect("small fixture total");
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new_with_total(
        8,
        usize::MAX,
        total,
        frame_bytes,
        crate::frame_queue_charge(0).expect("default frame overhead"),
        Duration::from_secs(1),
    )
    .expect("valid aggregate deferred geometry");
    let now = tokio::time::Instant::now();
    let enqueue =
        |queue: &mut DeferredPeerFrameQueue<DummyMsg>, peer_index: usize, topic: message::Topic| {
            queue.enqueue(
                peers[peer_index].clone(),
                frame(),
                topic,
                Some(u64::try_from(peer_index).expect("small peer index")),
                now + Duration::from_millis(u64::try_from(peer_index).expect("small peer index")),
            )
        };

    assert!(enqueue(&mut queue, 0, message::Topic::BlockSync).enqueued);
    assert!(enqueue(&mut queue, 1, message::Topic::BlockSync).enqueued);
    let third_ordinary = enqueue(&mut queue, 2, message::Topic::BlockSync);
    assert!(!third_ordinary.enqueued);
    assert_eq!(third_ordinary.overflow, 1);
    assert!(queue.by_peer.contains_key(&peers[0]));
    assert!(queue.by_peer.contains_key(&peers[1]));
    assert!(!queue.by_peer.contains_key(&peers[2]));

    assert!(
        enqueue(&mut queue, 3, message::Topic::ConsensusSafety).enqueued,
        "safety must use the additive reserve without evicting ordinary ownership"
    );
    let second_safety = enqueue(&mut queue, 4, message::Topic::ConsensusSafety);
    assert!(!second_safety.enqueued);
    assert_eq!(second_safety.overflow, 1);
    assert!(queue.by_peer.contains_key(&peers[0]));
    assert!(queue.by_peer.contains_key(&peers[1]));
    assert!(
        queue.safety_by_peer.contains_key(&peers[3]),
        "new safety work must not discard an already admitted safety witness"
    );
    for peer in &peers[4..=6] {
        assert!(!queue.safety_by_peer.contains_key(peer));
    }
    assert_eq!(queue.aggregate_budget.retained_total(), total);
    assert_eq!(queue.aggregate_budget.retained_ordinary(), frame_bytes * 2);
}

#[test]
fn deferred_aggregate_lease_survives_take_restore_and_releases_on_ttl() {
    let _guard = deferred_send_test_guard();
    let peer = PeerId::from(KeyPair::random().public_key().clone());
    let frame = RelayMessage::new(
        peer.clone(),
        RelayTarget::Direct(peer.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    );
    let frame_bytes = crate::frame_queue_charge(
        crate::peer::checked_data_message_wire_len(&frame).expect("count deferred fixture"),
    )
    .expect("deferred stream charge");
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new_with_total(
        8,
        usize::MAX,
        frame_bytes,
        0,
        crate::frame_queue_charge(0).expect("default frame overhead"),
        Duration::from_millis(5),
    )
    .expect("valid aggregate deferred geometry");
    let now = tokio::time::Instant::now();
    assert!(
        queue
            .enqueue(peer.clone(), frame, message::Topic::Other, Some(7), now,)
            .enqueued
    );
    assert_eq!(queue.aggregate_budget.retained_total(), frame_bytes);

    let (taken, expired) = queue.take_peer(&peer, now + Duration::from_millis(1));
    assert_eq!(expired, 0);
    assert_eq!(queue.aggregate_budget.retained_total(), frame_bytes);
    queue.restore_peer(peer.clone(), taken);
    assert_eq!(queue.aggregate_budget.retained_total(), frame_bytes);

    let (expired_entries, expired) = queue.take_peer(&peer, now + Duration::from_millis(20));
    assert!(expired_entries.is_empty());
    assert_eq!(expired, 1);
    assert_eq!(queue.aggregate_budget.retained_total(), 0);
}

#[test]
fn missing_session_defers_frame_and_schedules_reconnect() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45679);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));

    let now = tokio::time::Instant::now();
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (now + Duration::from_secs(1), Duration::from_millis(25)),
        )]),
    );

    let deferred_before = deferred_send_enqueued_count();
    let reconnect_before = session_reconnect_total();

    let frame = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    );
    assert!(
        network.send_frame_to_peer(&peer_id, frame, message::Topic::Other),
        "frame should be deferred when peer session is missing"
    );
    assert_eq!(
        network
            .deferred_send_queue
            .by_peer
            .get(&peer_id)
            .map(VecDeque::len),
        Some(1),
        "missing-session send should enqueue exactly one deferred frame"
    );
    assert!(
        !network.pending_connects.is_empty() || !network.connecting_peers.is_empty(),
        "missing-session defer should schedule reconnect work"
    );
    assert!(
        deferred_send_enqueued_count() >= deferred_before.saturating_add(1),
        "deferred send counter should increment"
    );
    assert!(
        session_reconnect_total() >= reconnect_before.saturating_add(1),
        "reconnect counter should increment"
    );
}

#[test]
fn unknown_peer_cannot_allocate_deferred_queue_state() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let frame = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    );

    assert!(
        !network.send_frame_to_peer(&peer_id, frame, message::Topic::Other),
        "a target outside the admitted topology must be rejected"
    );
    assert!(!network.deferred_send_queue.by_peer.contains_key(&peer_id));
    assert!(
        !network
            .deferred_send_queue
            .safety_by_peer
            .contains_key(&peer_id)
    );
}

#[test]
fn outside_topology_retransmit_is_not_misreported_as_delivered() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let frame = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        DeferredProgressMsg::Lane(1),
    );

    assert!(!network.send_frame_to_peer(&peer_id, frame, message::Topic::Consensus));
    assert!(!network.deferred_send_queue.by_peer.contains_key(&peer_id));
}

#[test]
fn missing_session_retains_unbound_consensus_frame_and_schedules_reconnect() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45681);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    let now = tokio::time::Instant::now();
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (now + Duration::from_secs(1), Duration::from_millis(25)),
        )]),
    );

    let deferred_before = deferred_send_enqueued_count();
    let reconnect_before = session_reconnect_total();

    let frame = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        DummyMsg,
    );
    assert!(
        network.send_frame_to_peer(&peer_id, frame, message::Topic::Consensus),
        "bounded admission should retain missing-session consensus progress"
    );
    let entries = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("missing-session consensus progress should be retained");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries.front().and_then(|entry| entry.bound_connection_id),
        None
    );
    assert_eq!(
        deferred_send_enqueued_count(),
        deferred_before.saturating_add(1),
        "retaining consensus progress should increment the deferred-send counter"
    );
    assert!(
        session_reconnect_total() >= reconnect_before.saturating_add(1),
        "missing-session consensus sends should schedule reconnect work"
    );
}

#[test]
fn missing_session_defers_consensus_but_not_control() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<RouteMsg>() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45697);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    let now = tokio::time::Instant::now();
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (now + Duration::from_secs(1), Duration::from_millis(25)),
        )]),
    );

    let lane = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        RouteMsg::Lane,
    );
    assert!(
        network.send_frame_to_peer(&peer_id, lane, message::Topic::Consensus),
        "consensus traffic is reliable progress"
    );

    let control = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        RouteMsg::Control,
    );
    assert!(
        !network.send_frame_to_peer(&peer_id, control, message::Topic::Control),
        "general control must stay lossy when no authenticated session exists"
    );
    let entries = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("consensus frame should remain retained");
    assert_eq!(entries.len(), 1);
    assert!(matches!(
        entries.front().map(|entry| entry.frame.payload),
        Some(RouteMsg::Lane)
    ));
}

#[test]
fn actor_progress_bypasses_full_deferred_owner_and_waits_for_writer_flush() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    network.deferred_send_queue =
        DeferredPeerFrameQueue::new(1, usize::MAX, Duration::from_secs(60));

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45698);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    let mut receivers =
        progress_test_session_for(&mut network, peer_id.clone(), peer_addr.clone(), 106, 1);
    let now = tokio::time::Instant::now();
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (now + Duration::from_secs(1), Duration::from_millis(25)),
        )]),
    );
    let occupied = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        DeferredProgressMsg::Chunk(1),
    );
    assert!(
        network
            .deferred_send_queue
            .enqueue(
                peer_id.clone(),
                occupied,
                message::Topic::ConsensusChunk,
                None,
                now,
            )
            .enqueued
    );

    let actor_budget = NetworkActorByteBudget::new(1, 0).expect("test actor owner");
    let actor_lease = actor_budget
        .try_reserve(1, false)
        .expect("reserve exact actor owner");
    let admitted = AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(99),
            peer_id: peer_id.clone(),
            priority: Priority::High,
        }),
        actor_lease,
    );

    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer mailbox admission must not retire actor ownership");
    assert_eq!(actor_budget.retained().total, 1);
    assert_eq!(
        network
            .deferred_send_queue
            .by_peer
            .get(&peer_id)
            .map_or(0, VecDeque::len),
        1,
        "actor-owned progress must not duplicate itself into deferred ownership"
    );
    assert_eq!(
        receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("synthetic writer must receive actor-owned progress")
            .payload,
        DeferredProgressMsg::Lane(99)
    );

    assert!(
        network.dispatch_reliable_actor_message(retained).is_ok(),
        "only a successful writer flush may retire actor ownership"
    );
    assert_eq!(actor_budget.retained().total, 0);
}

#[tokio::test(start_paused = true)]
async fn reply_flush_ack_completes_only_after_peer_writer_flush() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle: _handle,
        mut peer_receivers,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45718), 138, 32, 47, 77, false)
    else {
        return;
    };
    network.reply_writer_flush_timeout = Duration::from_millis(10);
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);

    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission alone cannot complete the reply");
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);
    tokio::time::advance(network.reply_writer_flush_timeout).await;
    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("peer writer receives and flushes the exact reply")
            .payload,
        DeferredProgressMsg::Lane(77)
    );
    assert_eq!(
        completion.poll(),
        NetworkReplyFlushAckStatus::Pending,
        "only the network actor may publish its observed writer flush"
    );

    assert!(
        network.dispatch_reliable_actor_message(retained).is_ok(),
        "a ready flush acknowledgement must win at the exact deadline"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(route.is_reply_writable());
    assert!(!peer_receivers.termination_requested());
}

#[tokio::test(start_paused = true)]
async fn ready_exact_reply_flush_wins_route_retirement() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        mut peer_receivers,
        retained_tenure: Some(tenure),
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45725), 145, 37, 52, 82, true)
    else {
        return;
    };
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission awaits completion");
    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("old writer publishes the exact full-flush witness")
            .payload,
        DeferredProgressMsg::Lane(82)
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);

    tenure.cancel();
    assert!(!route.is_active());
    assert!(
        network.dispatch_reliable_actor_message(retained).is_ok(),
        "an already-published exact flush must win route retirement"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn ready_exact_reply_flush_wins_connection_replacement() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        peer_receivers: mut old_receivers,
        delivery_peer,
        connection_id: old_connection_id,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45726), 146, 38, 53, 83, false)
    else {
        return;
    };
    network.reply_writer_flush_timeout = Duration::from_millis(10);
    let replacement_connection_id = 147;
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("old peer writer owns the exact occurrence");
    assert_eq!(
        old_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("old writer publishes the exact full-flush witness")
            .payload,
        DeferredProgressMsg::Lane(83)
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);

    let replacement_receivers = progress_test_session_for(
        &mut network,
        delivery_peer.clone(),
        socket_addr!(127.0.0.1:45727),
        replacement_connection_id,
        1,
    );
    tokio::time::advance(network.reply_writer_flush_timeout).await;
    assert!(
        network.dispatch_reliable_actor_message(retained).is_ok(),
        "an already-published exact flush must win replacement and deadline observation"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert_eq!(
        network
            .peers
            .get(&delivery_peer)
            .expect("replacement remains current")
            .conn_id,
        replacement_connection_id
    );

    assert!(
        !network.expire_reply_writer_occurrence(&route, old_connection_id),
        "an obsolete timeout cannot terminate the replacement after flush"
    );
    assert!(!replacement_receivers.termination_requested());
    assert!(
        !network
            .terminating_connections
            .contains(&replacement_connection_id)
    );
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn terminal_fence_observes_deadline_flush_published_after_initial_poll() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        mut peer_receivers,
        connection_id,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45730), 152, 40, 55, 85, false)
    else {
        return;
    };
    network.reply_writer_flush_timeout = Duration::from_millis(10);
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission awaits completion");

    tokio::time::advance(network.reply_writer_flush_timeout).await;
    assert!(
        network
            .dispatch_reliable_actor_message_inner(retained, || {
                assert_eq!(
                    peer_receivers
                        .try_recv_any_and_acknowledge_flush()
                        .expect("writer publishes after the optimistic poll")
                        .payload,
                    DeferredProgressMsg::Lane(85)
                );
            })
            .is_ok(),
        "the terminal fence must observe a deadline-gap flush"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(route.is_reply_writable());
    assert!(!peer_receivers.termination_requested());
    assert!(!network.terminating_connections.contains(&connection_id));
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn terminal_fence_observes_replacement_flush_published_after_initial_poll() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        peer_receivers: mut old_receivers,
        delivery_peer,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45731), 153, 41, 56, 86, false)
    else {
        return;
    };
    let replacement_connection_id = 154;
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("old peer writer owns the exact occurrence");

    let replacement_receivers = progress_test_session_for(
        &mut network,
        delivery_peer.clone(),
        socket_addr!(127.0.0.1:45732),
        replacement_connection_id,
        1,
    );
    assert!(
        network
            .dispatch_reliable_actor_message_inner(retained, || {
                assert_eq!(
                    old_receivers
                        .try_recv_consensus_and_acknowledge_flush()
                        .expect("old writer publishes after the optimistic poll")
                        .payload,
                    DeferredProgressMsg::Lane(86)
                );
            })
            .is_ok(),
        "the terminal fence must observe a replacement-gap flush"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(route.is_reply_writable());
    assert_eq!(
        network
            .peers
            .get(&delivery_peer)
            .expect("replacement remains current")
            .conn_id,
        replacement_connection_id
    );
    assert!(!old_receivers.termination_requested());
    assert!(!replacement_receivers.termination_requested());
    assert!(
        !network
            .terminating_connections
            .contains(&replacement_connection_id)
    );
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn terminal_fence_observes_inactive_route_flush_published_after_initial_poll() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        mut peer_receivers,
        connection_id,
        retained_tenure: Some(tenure),
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45733), 155, 42, 57, 87, true)
    else {
        return;
    };
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission awaits completion");

    tenure.cancel();
    assert!(!route.is_active());
    assert!(
        network
            .dispatch_reliable_actor_message_inner(retained, || {
                assert_eq!(
                    peer_receivers
                        .try_recv_any_and_acknowledge_flush()
                        .expect("writer publishes after the optimistic poll")
                        .payload,
                    DeferredProgressMsg::Lane(87)
                );
            })
            .is_ok(),
        "the terminal fence must observe an inactive-route-gap flush"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(!peer_receivers.termination_requested());
    assert!(!network.terminating_connections.contains(&connection_id));
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[test]
fn terminal_fence_observes_send_before_close_and_rejects_send_after_close() {
    let exact_target = PeerId::from(KeyPair::random().public_key().clone());
    let (ready_sender, ready_receiver) = tokio::sync::oneshot::channel();
    let mut ready = HashMap::from([(
        exact_target.clone(),
        PendingWriterFlush {
            receiver: ready_receiver,
        },
    )]);
    assert!(ready_sender.send(()).is_ok());
    assert!(exact_reply_flush_wins_terminal_fence(
        &mut ready,
        Some(&exact_target)
    ));
    assert!(ready.is_empty());

    let (late_sender, late_receiver) = tokio::sync::oneshot::channel();
    let mut late = HashMap::from([(
        exact_target.clone(),
        PendingWriterFlush {
            receiver: late_receiver,
        },
    )]);
    assert!(!exact_reply_flush_wins_terminal_fence(
        &mut late,
        Some(&exact_target)
    ));
    assert!(late.is_empty());
    assert!(
        late_sender.send(()).is_err(),
        "a writer which loses the terminal close cannot publish success"
    );

    let (topology_sender, topology_receiver) = tokio::sync::oneshot::channel();
    let mut topology = HashMap::from([(
        exact_target.clone(),
        PendingWriterFlush {
            receiver: topology_receiver,
        },
    )]);
    assert!(!exact_reply_flush_wins_terminal_fence(&mut topology, None));
    assert_eq!(topology.len(), 1);
    assert!(
        topology_sender.send(()).is_ok(),
        "topology traffic must not enter the exact-reply terminal fence"
    );
    assert!(matches!(
        topology
            .get_mut(&exact_target)
            .expect("topology receiver remains owned")
            .receiver
            .try_recv(),
        Ok(())
    ));
}

#[tokio::test(start_paused = true)]
async fn cancelled_pending_exact_reply_observes_ready_flush_before_release() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        mut peer_receivers,
        retained_tenure: Some(tenure),
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45734), 156, 43, 58, 88, true)
    else {
        return;
    };
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission awaits completion");
    let mut pending = ReliableActorPending::new(4);
    pending.push_back(retained);

    tenure.cancel();
    assert!(!route.is_active());
    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("writer publishes while the cancelled item is queued")
            .payload,
        DeferredProgressMsg::Lane(88)
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);
    assert_eq!(pending.release_cancelled_targets(), 1);
    assert_eq!(pending.len(), 0);
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(!peer_receivers.termination_requested());
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn pending_queue_drop_observes_ready_exact_flush_before_shutdown_close() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        mut peer_receivers,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45735), 157, 44, 59, 89, false)
    else {
        return;
    };
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission awaits completion");
    let mut pending = ReliableActorPending::new(4);
    pending.push_back(retained);

    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("writer publishes while the shutdown-owned item is queued")
            .payload,
        DeferredProgressMsg::Lane(89)
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);
    drop(pending);
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(route.is_reply_writable());
    assert!(!peer_receivers.termination_requested());
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn nonready_exact_reply_ack_cannot_keep_stale_route_alive() {
    for close_old_writer in [false, true] {
        let old_connection_id = if close_old_writer { 149 } else { 148 };
        let replacement_connection_id = if close_old_writer { 151 } else { 150 };
        let Some(ExactReplyActorFixture {
            mut network,
            handle,
            peer_receivers: old_receivers,
            delivery_peer,
            route,
            mut completion,
            admitted,
            ..
        }) = exact_reply_actor_fixture(
            socket_addr!(127.0.0.1:45728),
            old_connection_id,
            39,
            54,
            84,
            false,
        )
        else {
            return;
        };
        let retained = network
            .dispatch_reliable_actor_message(admitted)
            .expect_err("old peer writer owns the unflushed occurrence");
        assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);
        let old_receivers = if close_old_writer {
            drop(old_receivers);
            None
        } else {
            Some(old_receivers)
        };

        let replacement_receivers = progress_test_session_for(
            &mut network,
            delivery_peer.clone(),
            socket_addr!(127.0.0.1:45729),
            replacement_connection_id,
            1,
        );
        assert!(
            network.dispatch_reliable_actor_message(retained).is_ok(),
            "an empty or closed acknowledgement cannot retain a stale exact route"
        );
        assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Closed);
        assert!(!route.is_reply_writable());
        assert_eq!(
            network
                .peers
                .get(&delivery_peer)
                .expect("replacement remains current")
                .conn_id,
            replacement_connection_id
        );
        assert!(!replacement_receivers.termination_requested());
        assert!(
            !network
                .terminating_connections
                .contains(&replacement_connection_id)
        );
        assert_eq!(handle.network_actor_progress_budget.retained(), 0);
        drop(old_receivers);
    }
}

#[tokio::test(start_paused = true)]
async fn expired_exact_deadline_beats_closed_peer_writer_receiver() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        peer_receivers,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture(socket_addr!(127.0.0.1:45723), 143, 35, 50, 80, false)
    else {
        return;
    };
    network.reply_writer_flush_timeout = Duration::from_millis(10);
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("peer-writer admission awaits completion");

    tokio::time::advance(network.reply_writer_flush_timeout).await;
    drop(peer_receivers);
    assert!(
        network.dispatch_reliable_actor_message(retained).is_ok(),
        "an expired occurrence must not evade timeout via a closed writer receiver"
    );
    assert_eq!(
        completion.poll(),
        NetworkReplyFlushAckStatus::TimedOut,
        "only a published successful flush may win at the deadline"
    );
    assert!(!route.is_reply_writable());
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn adaptive_reply_attempt_flushes_between_base_and_doubled_deadline() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        mut peer_receivers,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture_with_admission(
        socket_addr!(127.0.0.1:45724),
        144,
        36,
        51,
        81,
        false,
        ExactReplyActorAdmission::Attempt(1),
    )
    else {
        return;
    };
    let base = Duration::from_millis(10);
    network.reply_writer_flush_timeout = base;
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("writer admission awaits its flush");

    tokio::time::advance(Duration::from_millis(15)).await;
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("attempt one owns twice the base timeout");
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);
    assert!(route.is_reply_writable());
    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("writer flushes between base and doubled deadline")
            .payload,
        DeferredProgressMsg::Lane(81)
    );
    assert!(network.dispatch_reliable_actor_message(retained).is_ok());
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[test]
fn adaptive_reply_timeout_scaling_handles_extreme_duration_without_panicking() {
    assert_eq!(
        scaled_reply_writer_flush_timeout(Duration::from_millis(1), 32),
        Duration::from_millis(1_u64 << 32),
        "u8 attempts must not saturate merely because a u32 multiplier cannot encode them"
    );
    assert_eq!(
        scaled_reply_writer_flush_timeout(Duration::MAX, 1),
        Duration::MAX
    );
    assert_eq!(
        scaled_reply_writer_flush_timeout(Duration::from_millis(u64::MAX), u8::MAX),
        Duration::MAX
    );
    let now = tokio::time::Instant::now();
    let deadline = ExactReplyWriterDeadline {
        admitted_at: now,
        timeout: scaled_reply_writer_flush_timeout(Duration::MAX, u8::MAX),
    };
    assert!(!deadline.expired_at(now));
}

// TODO: Add a four-peer authenticated socket test whose Byzantine peer
// keeps the inbound idle timer alive with valid frames while never reading
// its outbound stream; assert this actor deadline still drains only that
// connection and preserves sibling progress.
#[tokio::test(start_paused = true)]
async fn full_exact_writer_queue_times_out_closes_route_and_releases_actor_budget() {
    let Some(ExactReplyActorFixture {
        mut network,
        handle,
        peer_receivers,
        connection_id,
        route,
        mut completion,
        admitted,
        ..
    }) = exact_reply_actor_fixture_with_admission(
        socket_addr!(127.0.0.1:45719),
        139,
        33,
        48,
        78,
        false,
        ExactReplyActorAdmission::Prefill(1),
    )
    else {
        return;
    };
    network.reply_writer_flush_timeout = Duration::from_millis(10);
    network.disconnect_on_post_overflow = false;
    assert!(
        handle.network_actor_progress_budget.retained() > 0,
        "actor admission must retain the exact reply bytes"
    );
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("a full peer-writer queue retains actor ownership");

    tokio::time::advance(Duration::from_millis(9)).await;
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("retry polling must not reset or prematurely expire the deadline");
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);
    assert!(route.is_reply_writable());
    assert!(!peer_receivers.termination_requested());

    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(
        network.dispatch_reliable_actor_message(retained).is_ok(),
        "expired occurrence must release the actor owner"
    );
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::TimedOut);
    assert_eq!(
        completion.poll(),
        NetworkReplyFlushAckStatus::TimedOut,
        "timeout completion must remain terminal and never become flushed"
    );
    assert!(
        route.is_active(),
        "delivery authority drains separately from writer authority"
    );
    assert!(!route.is_reply_writable());
    assert!(peer_receivers.termination_requested());
    assert!(network.terminating_connections.contains(&connection_id));
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn topology_writer_full_retry_does_not_acquire_exact_reply_deadline() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    network.reply_writer_flush_timeout = Duration::from_millis(10);
    network.disconnect_on_post_overflow = false;
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let _ = handle
        .reliable_direct_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&HashSet::from([peer_id.clone()]), &handle.self_id);
    let peer_addr = socket_addr!(127.0.0.1:45722);
    let connection_id = 142;
    let (peer_handle, mut peer_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DeferredProgressMsg>>(1);
    peer_handle
        .post(RelayMessage::new(
            network.self_id.clone(),
            RelayTarget::Direct(peer_id.clone()),
            DEFAULT_RELAY_TTL,
            Priority::High,
            DeferredProgressMsg::Lane(1),
        ))
        .expect("prefill the topology peer-writer queue");
    insert_ref_peer(
        &mut network,
        peer_id.clone(),
        peer_addr,
        connection_id,
        peer_handle,
        true,
    );

    handle
        .post_recoverable(
            Post {
                data: DeferredProgressMsg::Lane(79),
                peer_id,
                priority: Priority::High,
            },
            None,
        )
        .expect("topology-authorized progress enters actor ownership");
    let admitted = progress_rx
        .try_recv()
        .expect("topology-authorized actor item");
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("full topology writer retains actor ownership");

    tokio::time::advance(Duration::from_secs(1)).await;
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("topology retry remains independent of reply timeout");
    assert!(!peer_receivers.termination_requested());
    assert!(handle.network_actor_progress_budget.retained() > 0);

    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("drain the prefilled topology writer slot")
            .payload,
        DeferredProgressMsg::Lane(1)
    );
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("writer admission still awaits its flush");
    assert_eq!(
        peer_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("flush the topology actor occurrence")
            .payload,
        DeferredProgressMsg::Lane(79)
    );
    assert!(network.dispatch_reliable_actor_message(retained).is_ok());
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[tokio::test(start_paused = true)]
async fn stale_reply_writer_deadline_does_not_terminate_replacement() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let old_connection_id = 140;
    let replacement_connection_id = 141;
    let tenure = test_reply_tenure(
        &network.reply_route_owner,
        delivery_peer.clone(),
        old_connection_id,
        34,
    );
    assert!(
        network
            .reply_route_tenures
            .insert(old_connection_id, Arc::clone(&tenure))
            .is_none()
    );
    let route = NetworkReplyRoute::new(semantic_target, tenure, 49);
    let replacement_receivers = progress_test_session_for(
        &mut network,
        delivery_peer.clone(),
        socket_addr!(127.0.0.1:45720),
        replacement_connection_id,
        1,
    );

    assert!(
        !network.expire_reply_writer_occurrence(&route, old_connection_id),
        "a stale timeout must not remove a replacement connection"
    );
    assert!(!route.is_reply_writable());
    assert_eq!(
        network
            .peers
            .get(&delivery_peer)
            .expect("replacement remains current")
            .conn_id,
        replacement_connection_id
    );
    assert!(!replacement_receivers.termination_requested());
    assert!(
        !network
            .terminating_connections
            .contains(&replacement_connection_id)
    );
}

#[tokio::test(start_paused = true)]
async fn reply_writer_deadline_retirement_is_idempotent() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let connection_id = 142;
    let tenure = test_reply_tenure(
        &network.reply_route_owner,
        delivery_peer.clone(),
        connection_id,
        35,
    );
    assert!(
        network
            .reply_route_tenures
            .insert(connection_id, Arc::clone(&tenure))
            .is_none()
    );
    let route = NetworkReplyRoute::new(semantic_target, tenure, 50);
    let peer_receivers = progress_test_session_for(
        &mut network,
        delivery_peer.clone(),
        socket_addr!(127.0.0.1:45721),
        connection_id,
        1,
    );

    assert!(network.expire_reply_writer_occurrence(&route, connection_id));
    let terminating_after_first = network.terminating_connections.len();
    let pending_connects_after_first = network.pending_connects.len();
    assert!(
        !network.expire_reply_writer_occurrence(&route, connection_id),
        "the same timeout cannot cancel its connection twice"
    );
    assert_eq!(
        network.terminating_connections.len(),
        terminating_after_first
    );
    assert_eq!(network.pending_connects.len(), pending_connects_after_first);
    assert!(peer_receivers.termination_requested());
    assert!(!route.is_reply_writable());
    assert!(!network.peers.contains_key(&delivery_peer));
}

#[test]
fn actor_progress_lease_survives_topology_transition() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45699);
    let actor_budget = NetworkActorByteBudget::new(1, 0).expect("test actor owner");
    let actor_lease = actor_budget
        .try_reserve(1, false)
        .expect("reserve exact actor owner");
    let admitted = AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(7),
            peer_id: peer_id.clone(),
            priority: Priority::High,
        }),
        actor_lease,
    );

    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("a target outside topology has no downstream owner");
    assert_eq!(actor_budget.retained().total, 1);
    assert!(!network.deferred_send_queue.by_peer.contains_key(&peer_id));

    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    let now = tokio::time::Instant::now();
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (now + Duration::from_secs(1), Duration::from_millis(25)),
        )]),
    );
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("topology alone is not a peer-writer flush");
    assert_eq!(actor_budget.retained().total, 1);
    assert!(!network.deferred_send_queue.by_peer.contains_key(&peer_id));

    let mut receivers = progress_test_session_for(&mut network, peer_id.clone(), peer_addr, 107, 1);
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("writer admission must retain the actor lease until flush");
    assert_eq!(
        receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("replacement writer connection receives the retained intent")
            .payload,
        DeferredProgressMsg::Lane(7)
    );
    assert!(network.dispatch_reliable_actor_message(retained).is_ok());
    assert_eq!(actor_budget.retained().total, 0);
}

#[test]
fn actor_progress_retries_exactly_once_on_peer_writer_replacement() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45706);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    let old_receivers =
        progress_test_session_for(&mut network, peer_id.clone(), peer_addr.clone(), 109, 1);

    let actor_budget = NetworkActorByteBudget::new(1, 0).expect("test actor owner");
    let admitted = AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(17),
            peer_id: peer_id.clone(),
            priority: Priority::High,
        }),
        actor_budget
            .try_reserve(1, false)
            .expect("reserve exact actor owner"),
    );
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("old writer has not flushed");

    let old = network
        .peers
        .remove(&peer_id)
        .expect("old generation must be present");
    old.handle.request_termination();
    drop(old_receivers);
    let mut new_receivers = progress_test_session_for(&mut network, peer_id, peer_addr, 110, 1);

    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("closed old acknowledgement must retry on the replacement writer");
    assert_eq!(
        new_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("replacement writer receives exactly one retry")
            .payload,
        DeferredProgressMsg::Lane(17)
    );
    assert!(matches!(
        new_receivers.try_recv_any(),
        Err(TryRecvError::Empty)
    ));
    assert!(network.dispatch_reliable_actor_message(retained).is_ok());
    assert_eq!(actor_budget.retained().total, 0);
}

#[test]
fn actor_progress_retry_round_robin_bypasses_partitioned_target() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let blocked_peer = PeerId::from(KeyPair::random().public_key().clone());
    let live_peer = PeerId::from(KeyPair::random().public_key().clone());
    let live_addr = socket_addr!(127.0.0.1:45700);
    let mut receivers =
        progress_test_session_for(&mut network, live_peer.clone(), live_addr, 101, 2);

    let actor_budget = NetworkActorByteBudget::new(2, 0).expect("test actor owner");
    let mut pending = ReliableActorPending::new(2);
    for (peer_id, tag) in [(blocked_peer, 1), (live_peer, 2)] {
        let actor_lease = actor_budget
            .try_reserve(1, false)
            .expect("reserve exact actor owner");
        pending.push_back(AdmittedNetworkMessage::new(
            NetworkMessage::Post(Post {
                data: DeferredProgressMsg::Lane(tag),
                peer_id,
                priority: Priority::High,
            }),
            actor_lease,
        ));
    }

    assert_eq!(
        network.retry_reliable_actor_messages(&mut pending, 2),
        0,
        "mailbox admission is not yet a writer flush"
    );
    assert_eq!(pending.len(), 2);
    assert_eq!(actor_budget.retained().total, 2);
    let delivered = receivers
        .try_recv_any_and_acknowledge_flush()
        .expect("responsive peer writer receives the retained progress frame");
    assert_eq!(delivered.payload, DeferredProgressMsg::Lane(2));
    assert_eq!(
        network.retry_reliable_actor_messages(&mut pending, 2),
        1,
        "the responsive writer flush must complete behind a partitioned source"
    );
    assert_eq!(pending.len(), 1);
    assert_eq!(actor_budget.retained().total, 1);
}

#[test]
fn cap_one_blocked_source_cannot_prevent_live_source_service() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let blocked_peer = PeerId::from(KeyPair::random().public_key().clone());
    let live_peer = PeerId::from(KeyPair::random().public_key().clone());
    let mut receivers = progress_test_session_for(
        &mut network,
        live_peer.clone(),
        socket_addr!(127.0.0.1:45704),
        105,
        1,
    );

    let budget =
        NetworkActorProgressBudget::new(1, 2, 2).expect("two one-item source lanes must fit");
    let shape = ProgressTicketShape {
        topic: message::Topic::Consensus,
        stream_wire_bytes: 1,
        broadcast: false,
        reply_writer_timeout_attempt: None,
        request_digest: Hash::new(b"blocked-live-source"),
        authority: None,
    };
    let blocked_source = ActorProgressSource {
        target: Some(blocked_peer.clone()),
        class: ActorProgressClass::Lane,
    };
    let live_source = ActorProgressSource {
        target: Some(live_peer.clone()),
        class: ActorProgressClass::Lane,
    };
    let ProgressLeaseAttempt::Ready {
        lease: blocked_lease,
        ticket: mut blocked_admission,
    } = budget.try_reserve_for_source(1, shape, blocked_source.clone(), None, None)
    else {
        panic!("first blocked-source item must own its single slot");
    };
    blocked_admission.commit();
    let ProgressLeaseAttempt::Waiting {
        ticket: Some(_blocked_retry_ticket),
        rank: 1,
    } = budget.try_reserve_for_source(1, shape, blocked_source, None, None)
    else {
        panic!("second blocked-source item must stay recoverably with its caller");
    };
    let ProgressLeaseAttempt::Ready {
        lease: live_lease,
        ticket: mut live_admission,
    } = budget.try_reserve_for_source(1, shape, live_source, None, None)
    else {
        panic!("a distinct responsive source must retain independent admission");
    };
    live_admission.commit();

    let mut pending = ReliableActorPending::new(2);
    pending.push_back(AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(1),
            peer_id: blocked_peer,
            priority: Priority::High,
        }),
        blocked_lease,
    ));
    assert_eq!(network.retry_reliable_actor_messages(&mut pending, 1), 0);
    pending.push_back(AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(2),
            peer_id: live_peer,
            priority: Priority::High,
        }),
        live_lease,
    ));

    assert_eq!(
        network.retry_reliable_actor_messages(&mut pending, 2),
        0,
        "one retained retry is serviced before the live source receives the next RR rank, but writer admission is not completion"
    );
    assert_eq!(pending.len(), 2);
    assert_eq!(
        receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("responsive source must reach the peer queue")
            .payload,
        DeferredProgressMsg::Lane(2)
    );
    assert_eq!(network.retry_reliable_actor_messages(&mut pending, 2), 1);
    assert_eq!(pending.len(), 1);
}

#[test]
fn actor_progress_lease_survives_debug_packet_loss_until_delivery_retries() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45701);
    let mut receivers = progress_test_session_for(&mut network, peer_id.clone(), peer_addr, 102, 2);
    network.debug_packet_loss_outbound_percent = 100;

    let actor_budget = NetworkActorByteBudget::new(1, 0).expect("test actor owner");
    let actor_lease = actor_budget
        .try_reserve(1, false)
        .expect("reserve exact actor owner");
    let admitted = AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(9),
            peer_id,
            priority: Priority::High,
        }),
        actor_lease,
    );

    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("synthetic loss must not acknowledge reliable ownership transfer");
    assert_eq!(actor_budget.retained().total, 1);
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));

    network.debug_packet_loss_outbound_percent = 0;
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("writer admission still awaits a flush acknowledgement");
    assert_eq!(actor_budget.retained().total, 1);
    assert_eq!(
        receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("peer writer owns the retried progress frame")
            .payload,
        DeferredProgressMsg::Lane(9)
    );
    assert!(network.dispatch_reliable_actor_message(retained).is_ok());
    assert_eq!(actor_budget.retained().total, 0);
}

#[test]
fn actor_broadcast_retry_targets_only_failed_peers() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let blocked_peer = PeerId::from(KeyPair::random().public_key().clone());
    let live_peer = PeerId::from(KeyPair::random().public_key().clone());
    let live_addr = socket_addr!(127.0.0.1:45702);
    let mut receivers =
        progress_test_session_for(&mut network, live_peer.clone(), live_addr, 103, 4);
    network.current_topology = HashSet::from([blocked_peer.clone(), live_peer]);
    network.deferred_send_queue =
        DeferredPeerFrameQueue::new(1, usize::MAX, Duration::from_secs(60));
    assert!(
        network
            .deferred_send_queue
            .enqueue(
                blocked_peer.clone(),
                RelayMessage::new(
                    network.self_id.clone(),
                    RelayTarget::Direct(blocked_peer.clone()),
                    DEFAULT_RELAY_TTL,
                    Priority::High,
                    DeferredProgressMsg::Lane(1),
                ),
                message::Topic::Consensus,
                None,
                tokio::time::Instant::now(),
            )
            .enqueued
    );

    let actor_budget = NetworkActorByteBudget::new(1, 0).expect("test actor owner");
    let admitted = AdmittedNetworkMessage::new(
        NetworkMessage::Broadcast(Broadcast {
            data: DeferredProgressMsg::Lane(2),
            priority: Priority::High,
        }),
        actor_budget
            .try_reserve(1, false)
            .expect("reserve exact actor owner"),
    );
    let retained = network
        .dispatch_reliable_actor_message(admitted)
        .expect_err("the saturated target must remain in the broadcast cursor");
    assert_eq!(
        receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("the live peer writer receives the first fanout attempt")
            .payload,
        DeferredProgressMsg::Lane(2)
    );

    let (prefilled, _) = network
        .deferred_send_queue
        .take_peer(&blocked_peer, tokio::time::Instant::now());
    drop(prefilled);
    let mut blocked_receivers = progress_test_session_for(
        &mut network,
        blocked_peer.clone(),
        socket_addr!(127.0.0.1:45705),
        108,
        1,
    );
    let retained = network
        .dispatch_reliable_actor_message(retained)
        .expect_err("new target writer admission still awaits its flush");
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
    assert_eq!(
        blocked_receivers
            .try_recv_any_and_acknowledge_flush()
            .expect("only the previously unavailable target receives the retry")
            .payload,
        DeferredProgressMsg::Lane(2)
    );
    assert!(network.dispatch_reliable_actor_message(retained).is_ok());
    assert_eq!(actor_budget.retained().total, 0);
    assert_eq!(
        network
            .deferred_send_queue
            .by_peer
            .get(&blocked_peer)
            .map_or(0, VecDeque::len),
        0,
        "actor-owned retry must never duplicate into the deferred queue"
    );
}

#[test]
fn distinct_broadcast_residual_is_target_isolated_and_its_rank_decreases() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let blocked_peer = PeerId::from(KeyPair::random().public_key().clone());
    let live_peer = PeerId::from(KeyPair::random().public_key().clone());
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(
            &HashSet::from([blocked_peer.clone(), live_peer.clone()]),
            &handle.self_id,
        );

    let direct_lease = reserve_direct_lane_actor_lease(
        &handle,
        &blocked_peer,
        99,
        "direct fixture must occupy only the blocked target lane",
    );

    let broadcast = |tag| Broadcast {
        data: DeferredProgressMsg::Lane(tag),
        priority: Priority::High,
    };
    let (first_ticket, first_rank) = match handle.broadcast_recoverable(broadcast(1), None) {
        Err(NetworkBroadcastAdmissionError::Backpressured {
            message,
            ticket,
            rank,
        }) => {
            assert_eq!(message.data, DeferredProgressMsg::Lane(1));
            (ticket, rank)
        }
        _ => panic!("only the blocked target copy must remain with the caller"),
    };
    assert_eq!(first_rank, 1);
    assert_eq!(first_ticket.pending_targets(), 1);
    let first_live = progress_rx
        .try_recv()
        .expect("responsive target receives the first broadcast");
    assert_eq!(
        first_live
            .progress_source()
            .and_then(|source| source.target.as_ref()),
        Some(&live_peer)
    );
    drop(first_live);

    let (second_ticket, second_rank) = match handle.broadcast_recoverable(broadcast(2), None) {
        Err(NetworkBroadcastAdmissionError::Backpressured {
            message,
            ticket,
            rank,
        }) => {
            assert_eq!(message.data, DeferredProgressMsg::Lane(2));
            (ticket, rank)
        }
        _ => panic!("later blocked copy must remain independently exact"),
    };
    assert_eq!(second_rank, 2);
    let second_live = progress_rx
        .try_recv()
        .expect("blocked target must not prevent later responsive fanout");
    assert_eq!(
        second_live
            .progress_source()
            .and_then(|source| source.target.as_ref()),
        Some(&live_peer)
    );
    drop(second_live);

    drop(direct_lease);
    handle
        .broadcast_recoverable(broadcast(1), Some(first_ticket))
        .expect("first target ticket acquires the released lane");
    let first_blocked = progress_rx
        .try_recv()
        .expect("first blocked target copy reaches actor ownership");
    let second_ticket = match handle.broadcast_recoverable(broadcast(2), Some(second_ticket)) {
        Err(NetworkBroadcastAdmissionError::Backpressured {
            ticket, rank: 1, ..
        }) => ticket,
        _ => panic!("committing the predecessor must decrease the next rank"),
    };
    drop(first_blocked);
    handle
        .broadcast_recoverable(broadcast(2), Some(second_ticket))
        .expect("second exact target copy eventually acquires the lane");
    assert!(progress_rx.try_recv().is_ok());
}

#[test]
fn exact_broadcast_retry_coalesces_but_distinct_and_direct_requests_do_not() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&HashSet::from([target.clone()]), &handle.self_id);
    let broadcast = |tag| Broadcast {
        data: DeferredProgressMsg::Lane(tag),
        priority: Priority::High,
    };

    handle
        .broadcast_recoverable(broadcast(1), None)
        .expect("first targetized broadcast owns the lane");
    let first = progress_rx.try_recv().expect("first exact actor child");
    handle
        .broadcast_recoverable(broadcast(1), None)
        .expect("identical canonical retry shares the existing owner");
    assert!(matches!(
        progress_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    let distinct_ticket = match handle.broadcast_recoverable(broadcast(2), None) {
        Err(NetworkBroadcastAdmissionError::Backpressured {
            ticket, rank: 1, ..
        }) => ticket,
        _ => panic!("distinct digest must retain independent target ownership"),
    };
    assert!(matches!(
        handle.post_recoverable(
            Post {
                data: DeferredProgressMsg::Lane(1),
                peer_id: target,
                priority: Priority::High,
            },
            None,
        ),
        Err(NetworkActorAdmissionError::Backpressured { .. })
    ));
    drop(first);
    handle
        .broadcast_recoverable(broadcast(2), Some(distinct_ticket))
        .expect("distinct copy crosses only after the exact owner retires");
    assert!(progress_rx.try_recv().is_ok());
}

#[test]
fn removed_membership_cancels_only_old_broadcast_debt_across_readd() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let topology = HashSet::from([target.clone()]);
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&topology, &handle.self_id);
    let _ = handle
        .reliable_direct_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&topology, &handle.self_id);

    let direct_lease = reserve_direct_lane_actor_lease(
        &handle,
        &target,
        7,
        "direct post must own the target lane across topology changes",
    );

    let message = Broadcast {
        data: DeferredProgressMsg::Lane(8),
        priority: Priority::High,
    };
    let old_ticket = match handle.broadcast_recoverable(message.clone(), None) {
        Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
        _ => panic!("old membership copy must remain with its caller"),
    };
    let old_generation = old_ticket
        .targets
        .front()
        .expect("old target debt")
        .membership
        .generation;
    let added = PeerId::from(KeyPair::random().public_key().clone());
    let expanded = HashSet::from([target.clone(), added.clone()]);
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&expanded, &handle.self_id);
    let old_ticket = match handle.broadcast_recoverable(message.clone(), Some(old_ticket)) {
        Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
        _ => panic!("an old target snapshot must not acquire an added membership"),
    };
    assert!(matches!(
        progress_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    let added_residual = match handle.broadcast_recoverable(
        Broadcast {
            data: DeferredProgressMsg::Lane(9),
            priority: Priority::High,
        },
        None,
    ) {
        Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
        _ => panic!("fresh fanout must retain only the still-blocked original target"),
    };
    let added_child = progress_rx
        .try_recv()
        .expect("fresh fanout includes the newly accepted membership");
    assert_eq!(
        added_child
            .progress_source()
            .and_then(|source| source.target.as_ref()),
        Some(&added)
    );
    drop((added_child, added_residual));
    let removed = {
        let mut shared = handle
            .reliable_broadcast_topology
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let removed = shared.reconcile(&HashSet::new(), &handle.self_id);
        assert_eq!(removed.len(), 2);
        assert!(shared.reconcile(&topology, &handle.self_id).is_empty());
        removed
    };
    for membership in &removed {
        handle
            .network_actor_progress_budget
            .cancel_membership(membership, true);
    }
    // Do not retry or drop `old_ticket`: topology reconciliation itself
    // must remove its old-generation rank. Once the unrelated direct
    // owner retires, a new direct request must not wait behind the
    // abandoned producer.
    drop(direct_lease);
    handle
        .post_recoverable(
            Post {
                data: DeferredProgressMsg::Lane(10),
                peer_id: target.clone(),
                priority: Priority::High,
            },
            None,
        )
        .expect("removed broadcast tenure cannot block a fresh direct owner");
    let fresh_direct = progress_rx
        .try_recv()
        .expect("fresh direct owner crosses after the old tenure is cancelled");
    let new_ticket = match handle.broadcast_recoverable(message.clone(), None) {
        Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
        _ => panic!("re-addition creates a new tenure behind the direct post"),
    };
    let new_generation = new_ticket
        .targets
        .front()
        .expect("new target debt")
        .membership
        .generation;
    assert_ne!(old_generation, new_generation);
    drop(fresh_direct);
    handle
        .broadcast_recoverable(message.clone(), Some(new_ticket))
        .expect("new membership copy crosses after the shared lane releases");
    let new_child = progress_rx
        .try_recv()
        .expect("new membership child enters actor ownership");

    // Ticket ids may reset when the removed waiter was the last one. A
    // delayed old retry/drop must match its complete old shape and cannot
    // cancel the newly admitted generation, even if the numeric id was
    // reused.
    handle
        .broadcast_recoverable(message, Some(old_ticket))
        .expect("delayed removed-tenure retry is an exact cancellation no-op");
    assert!(matches!(
        progress_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    drop(new_child);
}

#[test]
fn cancelled_target_child_with_pending_flush_ack_releases_exactly_once() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&HashSet::from([target.clone()]), &handle.self_id);
    handle
        .broadcast_recoverable(
            Broadcast {
                data: DeferredProgressMsg::Lane(3),
                priority: Priority::High,
            },
            None,
        )
        .expect("target child enters actor ownership");
    let mut child = progress_rx.try_recv().expect("targetized actor child");
    let Some(ProgressDeliveryAuthority::Topology(membership)) = child.progress_authority.as_ref()
    else {
        panic!("broadcast child carries exact topology authority");
    };
    let membership = Arc::clone(membership);
    let (ack_sender, ack_receiver) = tokio::sync::oneshot::channel();
    child.pending_flush_acks.insert(
        target.clone(),
        PendingWriterFlush {
            receiver: ack_receiver,
        },
    );

    let ordinary_budget = NetworkActorByteBudget::new(1, 0).expect("direct fixture owner");
    let direct = AdmittedNetworkMessage::new(
        NetworkMessage::Post(Post {
            data: DeferredProgressMsg::Lane(4),
            peer_id: target,
            priority: Priority::High,
        }),
        ordinary_budget
            .try_reserve(1, false)
            .expect("direct fixture byte owner"),
    );
    let mut pending = ReliableActorPending::new(2);
    pending.push_back(child);
    pending.push_back(direct);
    membership.cancel();
    assert_eq!(pending.release_cancelled_targets(), 1);
    assert_eq!(pending.len(), 1, "direct post remains exact");
    assert!(ack_sender.send(()).is_err());
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[test]
fn requested_topology_is_not_authority_and_closed_fanout_returns_all_targets() {
    let (handle, _safety_rx, _progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let requested = PeerId::from(KeyPair::random().public_key().clone());
    handle.update_topology(UpdateTopology(HashSet::from([requested])));
    let empty_ticket = match handle.broadcast_recoverable(
        Broadcast {
            data: DeferredProgressMsg::Lane(1),
            priority: Priority::High,
        },
        None,
    ) {
        Err(NetworkBroadcastAdmissionError::Backpressured {
            ticket:
                NetworkBroadcastAdmissionTicket {
                    needs_topology_snapshot: true,
                    ..
                },
            ..
        }) => match handle.broadcast_recoverable(
            Broadcast {
                data: DeferredProgressMsg::Lane(1),
                priority: Priority::High,
            },
            None,
        ) {
            Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
            _ => panic!("empty accepted topology must stay caller-owned"),
        },
        _ => panic!("a requested topology is not actor-accepted authority"),
    };
    assert!(empty_ticket.awaiting_topology_snapshot());
    assert_eq!(
        empty_ticket.pending_targets(),
        0,
        "no target count is invented before actor topology acceptance"
    );
    let (other_handle, _safety_rx, _progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    assert!(matches!(
        other_handle.broadcast_recoverable(
            Broadcast {
                data: DeferredProgressMsg::Lane(1),
                priority: Priority::High,
            },
            Some(empty_ticket),
        ),
        Err(NetworkBroadcastAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));
    let original_state = handle
        .network_actor_progress_budget
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(original_state.waiter_count, 0);
    assert_eq!(original_state.retained_items, 0);
    drop(original_state);

    let (closed_empty_handle, _safety_rx, closed_empty_progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let closed_empty_message = Broadcast {
        data: DeferredProgressMsg::Lane(2),
        priority: Priority::High,
    };
    let closed_empty_ticket =
        match closed_empty_handle.broadcast_recoverable(closed_empty_message.clone(), None) {
            Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
            _ => panic!("empty accepted topology must retain one unsnapshotted fanout"),
        };
    drop(closed_empty_progress_rx);
    match closed_empty_handle.broadcast_recoverable(closed_empty_message, Some(closed_empty_ticket))
    {
        Err(NetworkBroadcastAdmissionError::Closed { ticket, .. }) => {
            assert!(ticket.awaiting_topology_snapshot());
            assert_eq!(ticket.pending_targets(), 0);
        }
        _ => panic!("closed empty-topology actor must not report perpetual pressure"),
    }

    let (closed_owned_handle, _safety_rx, mut closed_owned_progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let closed_owned_target = PeerId::from(KeyPair::random().public_key().clone());
    let _ = closed_owned_handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(
            &HashSet::from([closed_owned_target]),
            &closed_owned_handle.self_id,
        );
    let closed_owned_message = Broadcast {
        data: DeferredProgressMsg::Lane(3),
        priority: Priority::High,
    };
    closed_owned_handle
        .broadcast_recoverable(closed_owned_message.clone(), None)
        .expect("first exact broadcast enters actor ownership");
    let closed_owned_child = closed_owned_progress_rx
        .try_recv()
        .expect("exact target child remains live for the close race");
    drop(closed_owned_progress_rx);
    assert!(matches!(
        closed_owned_handle.broadcast_recoverable(closed_owned_message, None),
        Err(NetworkBroadcastAdmissionError::Closed { .. })
    ));
    drop(closed_owned_child);

    let target = PeerId::from(KeyPair::random().public_key().clone());
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&HashSet::from([target.clone()]), &handle.self_id);
    let direct_lease = reserve_direct_lane_actor_lease(
        &handle,
        &target,
        11,
        "direct fixture must occupy the target lane",
    );
    let nonempty_ticket = match handle.broadcast_recoverable(
        Broadcast {
            data: DeferredProgressMsg::Lane(12),
            priority: Priority::High,
        },
        None,
    ) {
        Err(NetworkBroadcastAdmissionError::Backpressured { ticket, .. }) => ticket,
        _ => panic!("blocked target must return an aggregate with one live waiter"),
    };
    assert_eq!(nonempty_ticket.pending_targets(), 1);
    assert!(matches!(
        other_handle.broadcast_recoverable(
            Broadcast {
                data: DeferredProgressMsg::Lane(12),
                priority: Priority::High,
            },
            Some(nonempty_ticket),
        ),
        Err(NetworkBroadcastAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));
    let original_state = handle
        .network_actor_progress_budget
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(original_state.waiter_count, 0);
    assert_eq!(
        original_state.retained_items, 1,
        "invalid aggregate cleanup must leave the direct owner intact"
    );
    drop(original_state);
    drop(direct_lease);
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);

    let (handle, _safety_rx, progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let peers: HashSet<_> = (0..3)
        .map(|_| PeerId::from(KeyPair::random().public_key().clone()))
        .collect();
    let _ = handle
        .reliable_broadcast_topology
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reconcile(&peers, &handle.self_id);
    drop(progress_rx);
    match handle.broadcast_recoverable(
        Broadcast {
            data: DeferredProgressMsg::Lane(5),
            priority: Priority::High,
        },
        None,
    ) {
        Err(NetworkBroadcastAdmissionError::Closed { ticket, .. }) => {
            assert_eq!(ticket.pending_targets(), 3);
        }
        _ => panic!("closed actor must return every exact target copy"),
    }
}
