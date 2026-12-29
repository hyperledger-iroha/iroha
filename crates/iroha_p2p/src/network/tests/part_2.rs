#[tokio::test(flavor = "current_thread")]
async fn duplicate_configured_termination_does_not_advance_backoff_or_metrics() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12093),
        KeyPair::random().public_key().clone(),
    );
    let conn_id = 93;
    network
        .current_peers_addresses
        .push((peer.id().clone(), peer.address().clone()));
    let delivery_drain = Arc::new(InboundDeliveryDrain::new());
    let tenure = Arc::new(ReliableReplyRouteTenure {
        owner: Arc::clone(&network.reply_route_owner),
        _source_credits: crate::peer::message::AuthenticatedSourceCredits::new(1),
        delivery_peer: peer.id().clone(),
        connection_id: conn_id,
        connection_ordinal: 0,
        source_capacity: 8,
        delivery_active: AtomicBool::new(true),
        reply_writable: AtomicBool::new(true),
        delivery_drain: Arc::clone(&delivery_drain),
        termination_seen: AtomicBool::new(false),
    });
    network
        .reply_route_tenures
        .insert(conn_id, Arc::clone(&tenure));

    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id,
    });
    assert!(tenure.termination_seen.load(Ordering::Acquire));
    let key = peer.address().to_string();
    let first_schedule = network
        .retry_backoff
        .get(peer.id())
        .and_then(|by_address| by_address.get(&key))
        .cloned()
        .expect("configured dial target receives one reconnect schedule");

    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id,
    });
    let after_duplicate = network
        .retry_backoff
        .get(peer.id())
        .and_then(|by_address| by_address.get(&key))
        .cloned()
        .expect("the original reconnect schedule remains installed");
    assert_eq!(
        after_duplicate, first_schedule,
        "a duplicate configured-target notice must not invoke the scheduler again; that same scheduler call owns both backoff advancement and metrics"
    );
    assert!(
        network.reply_route_tenures.contains_key(&conn_id),
        "duplicate rejection is exercised while receiver ownership keeps the terminated tenure present"
    );

    delivery_drain.close_producer();
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if network.drain_service_messages(SERVICE_MESSAGE_BUDGET) > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("producer close must release the synthetic draining tenure");
    assert!(!network.reply_route_tenures.contains_key(&conn_id));
}

#[test]
fn cancelled_inbound_ask_reply_rolls_back_the_reserved_slot() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let conn_id = 731;
    let (reply, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);

    network.handle_service_message(ServiceMessage::InboundAsk {
        conn_id,
        remote_addr: "127.0.0.1:12731".parse().expect("remote address"),
        reply,
    });

    assert!(
        !network.incoming_pending.contains(&conn_id),
        "a requester cancelled at the admission boundary must not leak capacity"
    );
}

#[test]
fn stale_inbound_cancellation_is_idempotent_and_never_deaccounts_active_state() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let active_conn_id = 732;
    network.incoming_active.insert(active_conn_id);

    network.handle_service_message(ServiceMessage::InboundCancelled(active_conn_id));
    network.handle_service_message(ServiceMessage::InboundCancelled(active_conn_id));

    assert!(network.incoming_active.contains(&active_conn_id));
    assert!(!network.incoming_pending.contains(&active_conn_id));
}

#[tokio::test(flavor = "current_thread")]
async fn inbound_cancellation_retries_after_bounded_service_backpressure() {
    let (sender, mut receiver) = mpsc::channel::<ServiceMessage<WireMessage<DummyMsg>>>(1);
    sender
        .try_send(ServiceMessage::InboundCancelled(1))
        .expect("fill the bounded service queue");

    let guard = InboundReservationGuard::new(733, sender);
    drop(guard);
    assert!(matches!(
        receiver.recv().await,
        Some(ServiceMessage::InboundCancelled(1))
    ));
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(1), receiver.recv()).await,
        Ok(Some(ServiceMessage::InboundCancelled(733)))
    ));
}

#[test]
fn unauthenticated_cap_churn_cannot_displace_a_live_peer() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    let live_conn_id = 734;
    let live_peer = Peer::new(
        socket_addr!(127.0.0.1:12734),
        KeyPair::random().public_key().clone(),
    );
    let (live_handle, _live_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    insert_dummy_ref_peer(
        &mut network,
        live_peer.id().clone(),
        live_peer.address().clone(),
        live_conn_id,
        live_handle,
    );

    for offset in 0_u64..16 {
        let (reply, mut receiver) = tokio::sync::oneshot::channel();
        network.handle_service_message(ServiceMessage::InboundAsk {
            conn_id: 800 + offset,
            remote_addr: format!("127.0.0.1:{}", 12800 + offset)
                .parse()
                .expect("remote address"),
            reply,
        });
        assert!(!receiver.try_recv().expect("admission response"));
    }

    assert_eq!(network.peers.len(), 1);
    assert_eq!(
        network
            .peers
            .get(live_peer.id())
            .expect("the admitted peer must remain connected")
            .conn_id,
        live_conn_id
    );
    assert!(network.terminating_connections.is_empty());
    assert!(network.incoming_pending.is_empty());
}

#[test]
fn disconnected_connection_keeps_its_slot_until_matching_termination() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    let old_conn_id = 74;
    let new_conn_id = 75;
    let old_peer = Peer::new(
        socket_addr!(127.0.0.1:12074),
        KeyPair::random().public_key().clone(),
    );
    let (old_handle, old_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    insert_dummy_ref_peer(
        &mut network,
        old_peer.id().clone(),
        old_peer.address().clone(),
        old_conn_id,
        old_handle,
    );
    network.peer_reputations.record_connected(old_peer.id());

    network.disconnect_peer(old_peer.id());
    assert!(network.peers.is_empty());
    assert!(network.terminating_connections.contains(&old_conn_id));
    assert!(
        old_receivers.termination_requested(),
        "disconnect must explicitly cancel a writer that may be pinned by a non-reader"
    );
    assert_eq!(
        network.peer_reputations.score(old_peer.id()),
        0,
        "proactive disconnect must balance the accepted-generation reputation"
    );
    assert!(
        network.exceeds_caps(),
        "disconnect must not recycle a source-owner slot before actor teardown"
    );

    let (rejected_tx, mut rejected_rx) = tokio::sync::oneshot::channel();
    network.handle_service_message(ServiceMessage::InboundAsk {
        conn_id: new_conn_id,
        remote_addr: "127.0.0.1:12075".parse().expect("remote address"),
        reply: rejected_tx,
    });
    assert!(!rejected_rx.try_recv().expect("admission response"));
    assert!(!network.incoming_pending.contains(&new_conn_id));

    network.peer_terminated(Terminated {
        peer: Some(old_peer.clone()),
        conn_id: old_conn_id,
    });
    // A duplicate/stale notice must not consume or release another slot.
    network.peer_terminated(Terminated {
        peer: Some(old_peer),
        conn_id: old_conn_id,
    });
    assert!(network.terminating_connections.is_empty());
    assert!(!network.exceeds_caps());

    let (accepted_tx, mut accepted_rx) = tokio::sync::oneshot::channel();
    network.handle_service_message(ServiceMessage::InboundAsk {
        conn_id: new_conn_id,
        remote_addr: "127.0.0.1:12075".parse().expect("remote address"),
        reply: accepted_tx,
    });
    assert!(accepted_rx.try_recv().expect("admission response"));
    assert!(network.incoming_pending.contains(&new_conn_id));
}

#[test]
fn replacement_connection_tracks_predecessor_until_termination() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(2);
    let old_conn_id = 76;
    let new_conn_id = 77;
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12076),
        KeyPair::random().public_key().clone(),
    );
    replace_test_authenticated_source_geometry(
        &mut network,
        2,
        Some(HashSet::from([peer.id().clone()])),
    );
    network.current_topology.insert(peer.id().clone());
    let (old_handle, old_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    insert_dummy_ref_peer(
        &mut network,
        peer.id().clone(),
        peer.address().clone(),
        old_conn_id,
        old_handle,
    );
    network.peer_reputations.record_connected(peer.id());
    network.incoming_active.insert(old_conn_id);
    network.outbound_connections.insert(old_conn_id);
    network.incoming_pending.insert(new_conn_id);
    let semantic_origin = PeerId::from(KeyPair::random().public_key().clone());
    let old_reply_tenure = test_reply_tenure(
        &network.reply_route_owner,
        peer.id().clone(),
        old_conn_id,
        0,
    );
    assert!(
        network
            .reply_route_tenures
            .insert(old_conn_id, Arc::clone(&old_reply_tenure))
            .is_none()
    );
    network.next_reply_connection_ordinal = 1;
    network.next_reply_delivery_ordinal = 1;
    let old_reply_route = NetworkReplyRoute::new(semantic_origin.clone(), old_reply_tenure, 0);
    let old_reply_authority = ProgressDeliveryAuthority::Reply(old_reply_route.clone());
    let old_reply_source = ActorProgressSource {
        target: Some(peer.id().clone()),
        class: ActorProgressClass::Lane,
    };
    let retained_shape = ProgressTicketShape {
        topic: message::Topic::Consensus,
        stream_wire_bytes: 1,
        broadcast: false,
        reply_writer_timeout_attempt: Some(0),
        request_digest: Hash::new(b"old-reply-retained"),
        authority: Some(old_reply_authority.identity()),
    };
    let ProgressLeaseAttempt::Ready {
        lease: old_reply_lease,
        ticket: mut retained_ticket,
    } = network
        .network_actor_progress_budget
        .try_reserve_for_source(
            1,
            retained_shape,
            old_reply_source.clone(),
            Some(&old_reply_authority),
            None,
        )
    else {
        panic!("old reply fixture must retain its source lane");
    };
    retained_ticket.commit();
    let waiting_shape = ProgressTicketShape {
        request_digest: Hash::new(b"old-reply-waiter"),
        ..retained_shape
    };
    let ProgressLeaseAttempt::Waiting {
        ticket: Some(old_reply_waiter),
        rank: 1,
    } = network
        .network_actor_progress_budget
        .try_reserve_for_source(
            1,
            waiting_shape,
            old_reply_source,
            Some(&old_reply_authority),
            None,
        )
    else {
        panic!("old reply fixture must retain one exact waiter");
    };
    let deferred = dummy_relay_frame(network.self_id.clone(), peer.id(), Priority::High);
    let deferred_outcome = network.deferred_send_queue.enqueue(
        peer.id().clone(),
        deferred,
        message::Topic::Other,
        Some(old_conn_id),
        tokio::time::Instant::now(),
    );
    assert!(deferred_outcome.enqueued);

    let (mut new_receivers, _peer_message_receiver) =
        connect_dummy_peer(&mut network, &peer, new_conn_id, 1, RelayRole::Disabled);

    assert_eq!(network.peers[peer.id()].conn_id, new_conn_id);
    let new_reply_tenure = Arc::clone(
        network
            .reply_route_tenures
            .get(&new_conn_id)
            .expect("replacement installs its exact reply tenure"),
    );
    let new_reply_route = NetworkReplyRoute::new(
        semantic_origin,
        new_reply_tenure,
        network.next_reply_delivery_ordinal,
    );
    assert!(
        old_reply_route.is_active(),
        "replacement keeps authenticated local deliveries valid until termination drains"
    );
    assert!(
        !old_reply_route.is_reply_writable(),
        "replacement closes the predecessor writer immediately"
    );
    assert_eq!(
        old_reply_waiter.rank(),
        None,
        "replacement cancellation removes caller-held old-tenure ranks"
    );
    assert!(new_reply_route.is_active());
    assert_eq!(
        new_reply_route.source_update_from(&old_reply_route),
        Ok(NetworkReplyRouteSourceUpdate::Reconnected)
    );
    assert_eq!(new_reply_route.source_key(), old_reply_route.source_key());
    assert!(network.terminating_connections.contains(&old_conn_id));
    assert!(
        old_receivers.termination_requested(),
        "the replaced connection must release any blocked writer and its progress lease"
    );
    assert!(
        !new_receivers.termination_requested(),
        "replacement must not inherit its predecessor's cancellation"
    );
    assert!(
        new_receivers.try_recv_any().is_ok(),
        "peer-owned deferred progress must remain queued on the replacement connection"
    );
    assert_eq!(
        network.peer_reputations.score(peer.id()),
        1,
        "replacement must exchange, rather than accumulate, one live-connection score"
    );
    assert!(!network.incoming_active.contains(&old_conn_id));
    assert!(network.incoming_active.contains(&new_conn_id));
    assert!(network.exceeds_caps());

    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id: old_conn_id,
    });
    assert!(!old_reply_route.is_active());
    assert!(network.terminating_connections.is_empty());
    assert_eq!(
        network.peers[peer.id()].conn_id,
        new_conn_id,
        "stale predecessor termination must not remove the replacement"
    );
    assert!(
        new_reply_route.is_active(),
        "stale connection termination must not cancel the replacement tenure's reply route"
    );
    assert!(
        network
            .reply_route_tenures
            .get(&new_conn_id)
            .is_some_and(|tenure| Arc::ptr_eq(tenure, &new_reply_route.tenure))
    );
    assert!(
        network.retry_backoff.is_empty(),
        "a retired outbound connection must not reintroduce backoff while its replacement is live"
    );
    assert!(!network.exceeds_caps());

    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id: new_conn_id,
    });
    assert!(network.peers.is_empty());
    assert!(network.terminating_connections.is_empty());
    assert!(network.incoming_active.is_empty());
    assert!(
        !new_reply_route.is_active(),
        "replacement-connection termination cancels its exact reply route"
    );
    assert!(!network.reply_route_tenures.contains_key(&new_conn_id));
    assert_eq!(network.peer_reputations.score(peer.id()), 0);
    drop((old_reply_waiter, old_reply_lease));
}

#[tokio::test(flavor = "current_thread")]
async fn reply_route_tenure_retires_only_after_final_receiver_guard_drops() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12087),
        KeyPair::random().public_key().clone(),
    );
    network.max_total_connections = Some(2);
    // `peer_connected` acquires dispatch and reply-route ownership from
    // the protected authenticated-source geometry before publishing the
    // producer handles. Install the same frozen source set production
    // derives from topology before admitting this synthetic connection.
    replace_test_authenticated_source_geometry(
        &mut network,
        2,
        Some(HashSet::from([peer.id().clone()])),
    );
    network.current_topology.insert(peer.id().clone());
    let old_conn_id = 87;
    let new_conn_id = 88;
    let old_delivery_drain = Arc::new(InboundDeliveryDrain::new());
    network.incoming_pending.insert(old_conn_id);
    let (old_handle, old_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    let (old_sender_tx, mut old_sender_rx) = tokio::sync::oneshot::channel();
    network.peer_connected(Connected {
        peer: peer.clone(),
        connection_id: old_conn_id,
        ready_peer_handle: old_handle,
        peer_message_sender: old_sender_tx,
        delivery_drain: Arc::clone(&old_delivery_drain),
        disambiguator: 0,
        relay_role: RelayRole::Disabled,
        scion_supported: false,
        trust_gossip: true,
    });
    let old_senders = old_sender_rx
        .try_recv()
        .expect("authenticated connection receives its dispatch owners");
    let old_tenure = Arc::clone(
        network
            .reply_route_tenures
            .get(&old_conn_id)
            .expect("accepted connection installs its reply tenure"),
    );
    let old_route = NetworkReplyRoute::new(peer.id().clone(), old_tenure, 0);
    let frame = dummy_relay_frame(peer.id().clone(), peer.id(), Priority::High);
    let mut delivered = PeerMessage::new_for_connection(peer.clone(), frame, 1, old_conn_id);
    assert!(
        old_senders
            .transfer_before_send_for_test(&mut delivered, message::Topic::Other, Priority::High,)
            .await
    );
    delivered.set_reply_route(old_route.clone());
    let (_origin, _authenticated_via, _payload, _bytes, retained_route, receiver_guard) =
        delivered.into_parts_with_reply_route();
    let retained_route = retained_route.expect("final consumer preserves its exact route");

    network.incoming_pending.insert(new_conn_id);
    let (_new_receivers, _new_sender_rx) =
        connect_dummy_peer(&mut network, &peer, new_conn_id, 1, RelayRole::Disabled);
    assert!(old_receivers.termination_requested());
    assert!(retained_route.is_active());
    assert!(!retained_route.is_reply_writable());

    drop(old_senders);
    old_delivery_drain.close_producer();
    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id: old_conn_id,
    });
    assert!(retained_route.is_active());
    assert!(!retained_route.is_reply_writable());
    assert!(network.reply_route_tenures.contains_key(&old_conn_id));
    assert!(network.terminating_connections.contains(&old_conn_id));
    assert_eq!(network.drain_service_messages(SERVICE_MESSAGE_BUDGET), 0);

    drop(receiver_guard);
    let drained = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let drained = network.drain_service_messages(SERVICE_MESSAGE_BUDGET);
            if drained > 0 {
                break drained;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("final receiver release must publish the delivery-drain fence");
    assert_eq!(drained, 1);
    assert!(!retained_route.is_active());
    assert!(!network.reply_route_tenures.contains_key(&old_conn_id));
    assert!(!network.terminating_connections.contains(&old_conn_id));
    assert_eq!(network.drain_service_messages(SERVICE_MESSAGE_BUDGET), 0);
    assert_eq!(network.peers[peer.id()].conn_id, new_conn_id);
}

#[test]
fn network_actor_drop_retires_routes_and_only_its_waiters() {
    let Some(mut first_actor) = bare_network() else {
        return;
    };
    let Some(mut independent_actor) = bare_network() else {
        return;
    };
    let prepare_waiter = |actor: &mut NetworkBase<DummyMsg, ChaCha20Poly1305>,
                          connection_id: ConnectionId,
                          connection_ordinal: u128,
                          label: &'static [u8]| {
        let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
        let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
        let tenure = test_reply_tenure(
            &actor.reply_route_owner,
            delivery_peer.clone(),
            connection_id,
            connection_ordinal,
        );
        assert!(
            actor
                .reply_route_tenures
                .insert(connection_id, Arc::clone(&tenure))
                .is_none()
        );
        let route = NetworkReplyRoute::new(semantic_target, tenure, connection_ordinal);
        let authority = ProgressDeliveryAuthority::Reply(route.clone());
        let source = ActorProgressSource {
            target: Some(delivery_peer),
            class: ActorProgressClass::Lane,
        };
        let retained_shape = ProgressTicketShape {
            topic: message::Topic::Consensus,
            stream_wire_bytes: 1,
            broadcast: false,
            reply_writer_timeout_attempt: Some(0),
            request_digest: Hash::new_from_chunks(&[label, b"retained"]),
            authority: Some(authority.identity()),
        };
        let ProgressLeaseAttempt::Ready {
            lease,
            ticket: mut retained_ticket,
        } = actor.network_actor_progress_budget.try_reserve_for_source(
            1,
            retained_shape,
            source.clone(),
            Some(&authority),
            None,
        )
        else {
            panic!("reply teardown fixture must retain its source lane");
        };
        retained_ticket.commit();
        let waiting_shape = ProgressTicketShape {
            request_digest: Hash::new_from_chunks(&[label, b"waiting"]),
            ..retained_shape
        };
        let ProgressLeaseAttempt::Waiting {
            ticket: Some(waiter),
            rank: 1,
        } = actor.network_actor_progress_budget.try_reserve_for_source(
            1,
            waiting_shape,
            source,
            Some(&authority),
            None,
        )
        else {
            panic!("reply teardown fixture must retain one exact waiter");
        };
        (route, lease, waiter)
    };

    let (first_route, _first_lease, first_waiter) =
        prepare_waiter(&mut first_actor, 901, 41, b"first actor");
    let (independent_route, _independent_lease, independent_waiter) =
        prepare_waiter(&mut independent_actor, 901, 41, b"independent actor");
    assert!(first_route.is_active());
    assert!(independent_route.is_active());
    assert_eq!(first_waiter.rank(), Some(1));
    assert_eq!(independent_waiter.rank(), Some(1));

    drop(first_actor);
    assert!(
        !first_route.is_active(),
        "actor drop must revoke every externally retained route tenure"
    );
    assert_eq!(
        first_waiter.rank(),
        None,
        "actor drop must remove every waiter authorized by its retired tenures"
    );
    assert!(
        independent_route.is_active(),
        "another actor's source tenure must not inherit teardown"
    );
    assert_eq!(
        independent_waiter.rank(),
        Some(1),
        "another actor's source waiter must keep its independent rank"
    );

    drop(independent_actor);
    assert!(!independent_route.is_active());
    assert_eq!(independent_waiter.rank(), None);
}

#[tokio::test(flavor = "current_thread")]
async fn reconnecting_peer_cannot_multiply_retained_source_credits() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.authenticated_source_credit_capacity = 1;
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12077),
        KeyPair::random().public_key().clone(),
    );
    replace_test_authenticated_source_geometry(
        &mut network,
        2,
        Some(HashSet::from([peer.id().clone()])),
    );
    network.current_topology.insert(peer.id().clone());

    let old_conn_id = 177;
    network.incoming_pending.insert(old_conn_id);
    let (old_handle, old_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    let (old_sender_tx, mut old_sender_rx) = tokio::sync::oneshot::channel();
    let old_delivery_drain = Arc::new(InboundDeliveryDrain::new());
    network.peer_connected(Connected {
        peer: peer.clone(),
        connection_id: old_conn_id,
        ready_peer_handle: old_handle,
        peer_message_sender: old_sender_tx,
        delivery_drain: Arc::clone(&old_delivery_drain),
        disambiguator: 0,
        relay_role: RelayRole::Disabled,
        scion_supported: false,
        trust_gossip: true,
    });
    let old_senders = old_sender_rx
        .try_recv()
        .expect("first authenticated connection receives its dispatch owners");
    let mut retained_old_message = PeerMessage::new(
        peer.clone(),
        dummy_relay_frame(network.self_id.clone(), peer.id(), Priority::High),
        1,
    );
    assert!(
        old_senders
            .transfer_before_send_for_test(
                &mut retained_old_message,
                message::Topic::Other,
                Priority::High,
            )
            .await
    );
    let (_peer, _authenticated_via, _payload, _bytes, retained_old_guard) =
        retained_old_message.into_parts();
    // Model transport teardown after the admitted message has already
    // crossed into an application backlog. The terminal retention guard is
    // now the only strong reference which can preserve the PeerId owner.
    drop(old_senders);
    old_delivery_drain.close_producer();

    let new_conn_id = 178;
    network.incoming_pending.insert(new_conn_id);
    let (new_handle, _new_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    let (new_sender_tx, mut new_sender_rx) = tokio::sync::oneshot::channel();
    let new_delivery_drain = Arc::new(InboundDeliveryDrain::new());
    network.peer_connected(Connected {
        peer: peer.clone(),
        connection_id: new_conn_id,
        ready_peer_handle: new_handle,
        peer_message_sender: new_sender_tx,
        delivery_drain: new_delivery_drain,
        disambiguator: 1,
        relay_role: RelayRole::Disabled,
        scion_supported: false,
        trust_gossip: true,
    });
    assert!(
        old_receivers.termination_requested(),
        "replacement must tear down the predecessor connection"
    );
    let new_senders = new_sender_rx
        .try_recv()
        .expect("replacement receives the PeerId-keyed dispatch owner");
    let mut replacement_message = PeerMessage::new(
        peer.clone(),
        dummy_relay_frame(network.self_id.clone(), peer.id(), Priority::High),
        1,
    );
    assert!(
        !new_senders
            .transfer_before_send_for_test(
                &mut replacement_message,
                message::Topic::Other,
                Priority::High,
            )
            .await,
        "a reconnect must not mint another high-lane count share while old work remains"
    );

    drop(retained_old_guard);
    assert!(
        new_senders
            .transfer_before_send_for_test(
                &mut replacement_message,
                message::Topic::Other,
                Priority::High,
            )
            .await,
        "the replacement advances as soon as the prior connection's terminal guard drops"
    );
}

#[test]
fn rejected_authenticated_connection_is_cancelled_and_remains_cap_accounted() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let conn_id = 78;
    let peer_key_pair = KeyPair::random();
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12078),
        peer_key_pair.public_key().clone(),
    );
    network.max_total_connections = Some(1);
    network.incoming_pending.insert(conn_id);

    // An empty permissioned topology rejects an untrusted authenticated observer.
    let (receivers, mut peer_message_receiver) =
        connect_dummy_peer(&mut network, &peer, conn_id, 0, RelayRole::Disabled);

    assert!(network.peers.is_empty());
    assert!(!network.incoming_pending.contains(&conn_id));
    assert!(!network.incoming_active.contains(&conn_id));
    assert!(network.terminating_connections.contains(&conn_id));
    assert!(network.exceeds_caps());
    assert!(receivers.termination_requested());
    assert_eq!(network.peer_reputations.score(peer.id()), 0);
    assert!(matches!(
        peer_message_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));

    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id,
    });
    assert!(network.terminating_connections.is_empty());
    assert!(!network.exceeds_caps());
    assert!(
        network.retry_backoff.is_empty(),
        "rejected inbound identity churn must not accumulate redial state"
    );
    assert_eq!(network.peer_reputations.score(peer.id()), 0);
}

#[test]
fn public_observer_is_rejected_before_source_authority_and_admitted_after_explicit_empty() {
    let Some(mut network) = bare_network() else {
        return;
    };
    replace_test_authenticated_source_geometry(&mut network, 1, None);
    network.consensus_caps = Some(crate::ConsensusHandshakeCaps {
        mode: crate::ConsensusMode::Npos,
        proto_version: 1,
        consensus_fingerprint: [0; 32],
        config: crate::ConsensusConfigCaps {
            execution_policy_hash: [0; 32],
            nexus_policy_digest: [0; 32],
            v2_config_fingerprint: [0; 32],
            ivm_gas_schedule_hash: [0; 32],
        },
    });
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12081),
        KeyPair::random().public_key().clone(),
    );

    let first_conn_id = 81;
    network.incoming_pending.insert(first_conn_id);
    let (first_receivers, mut first_receiver) =
        connect_dummy_peer(&mut network, &peer, first_conn_id, 0, RelayRole::Disabled);
    assert!(first_receivers.termination_requested());
    assert!(matches!(
        first_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    assert!(!network.peers.contains_key(peer.id()));
    network.peer_terminated(Terminated {
        peer: Some(peer.clone()),
        conn_id: first_conn_id,
    });

    assert!(
        network
            .inbound_frame_byte_budgets
            .install_protected_sources(HashSet::new())
    );
    let second_conn_id = 82;
    network.incoming_pending.insert(second_conn_id);
    let (second_receivers, mut second_receiver) =
        connect_dummy_peer(&mut network, &peer, second_conn_id, 1, RelayRole::Disabled);
    assert!(second_receiver.try_recv().is_ok());
    assert!(!second_receivers.termination_requested());
    assert_eq!(network.peers[peer.id()].conn_id, second_conn_id);
}

#[test]
fn failed_authenticated_handoff_never_installs_a_zombie_peer() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let conn_id = 79;
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12079),
        KeyPair::random().public_key().clone(),
    );
    replace_test_authenticated_source_geometry(
        &mut network,
        2,
        Some(HashSet::from([peer.id().clone()])),
    );
    network.current_topology.insert(peer.id().clone());
    network.incoming_pending.insert(conn_id);
    let (handle, receivers) = crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    let (peer_message_sender, peer_message_receiver) = tokio::sync::oneshot::channel();
    drop(peer_message_receiver);

    network.peer_connected(Connected {
        peer: peer.clone(),
        connection_id: conn_id,
        ready_peer_handle: handle,
        peer_message_sender,
        delivery_drain: InboundDeliveryDrain::completed_for_test(),
        disambiguator: 0,
        relay_role: RelayRole::Disabled,
        scion_supported: false,
        trust_gossip: true,
    });

    assert!(!network.peers.contains_key(peer.id()));
    assert!(!network.incoming_pending.contains(&conn_id));
    assert!(!network.incoming_active.contains(&conn_id));
    assert!(network.terminating_connections.contains(&conn_id));
    assert!(receivers.termination_requested());
    assert_eq!(network.peer_reputations.score(peer.id()), 0);
    assert!(!network.last_active.contains_key(peer.id()));
    assert!(!network.address_book.contains_key(peer.id()));
    assert!(!network.peer_capabilities.contains_key(peer.id()));
}

#[test]
fn configured_assist_hub_connection_cannot_overflow_reliable_geometry() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Assist;
    let validator = PeerId::from(KeyPair::random().public_key().clone());
    replace_test_authenticated_source_geometry(
        &mut network,
        1,
        Some(HashSet::from([validator.clone()])),
    );
    network.requested_topology.insert(validator.clone());
    network.current_topology.insert(validator.clone());
    let hub = Peer::new(
        socket_addr!(127.0.0.1:12093),
        KeyPair::random().public_key().clone(),
    );
    network.relay_hub_addresses.push(hub.address().clone());
    network.relay_trusted_peers.insert(hub.id().clone());
    network
        .peer_reputations
        .set_trusted(&HashSet::from([hub.id().clone()]));
    let conn_id = 2_093;
    network.incoming_pending.insert(conn_id);
    let (receivers, mut peer_message_receiver) =
        connect_dummy_peer(&mut network, &hub, conn_id, 0, RelayRole::Hub);

    assert!(matches!(
        peer_message_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    assert!(receivers.termination_requested());
    assert!(network.terminating_connections.contains(&conn_id));
    assert!(!network.peers.contains_key(hub.id()));
    assert_eq!(network.current_topology, HashSet::from([validator]));
    assert!(
        network.relay_hub_peer.is_none(),
        "over-capacity hub admission must leave the prior assist selection unchanged"
    );
}

#[test]
fn rejected_inbound_identity_churn_leaves_no_retry_or_session_state() {
    let Some(mut network) = bare_network() else {
        return;
    };
    replace_test_authenticated_source_geometry(&mut network, 1, Some(HashSet::new()));

    for offset in 0_u16..128 {
        let conn_id = 1_000 + u64::from(offset);
        let peer = Peer::new(
            format!("127.0.0.1:{}", 20_000 + offset)
                .parse()
                .expect("churn address"),
            KeyPair::random().public_key().clone(),
        );
        network.incoming_pending.insert(conn_id);
        let (receivers, _peer_message_receiver) =
            connect_dummy_peer(&mut network, &peer, conn_id, 0, RelayRole::Disabled);
        assert!(receivers.termination_requested());
        network.peer_terminated(Terminated {
            peer: Some(peer),
            conn_id,
        });
    }

    assert!(network.peers.is_empty());
    assert!(network.connecting_peers.is_empty());
    assert!(network.outbound_connections.is_empty());
    assert!(network.incoming_pending.is_empty());
    assert!(network.incoming_active.is_empty());
    assert!(network.terminating_connections.is_empty());
    assert!(network.retry_backoff.is_empty());
    assert!(network.peer_reputations.inner.is_empty());
    assert!(network.last_active.is_empty());
    assert!(network.address_book.is_empty());
    assert!(network.peer_capabilities.is_empty());
    assert!(network.current_topology.is_empty());
}

#[test]
fn accepted_public_observer_churn_does_not_expand_consensus_or_metadata_state() {
    let Some(mut network) = bare_network() else {
        return;
    };
    replace_test_authenticated_source_geometry(&mut network, 1, Some(HashSet::new()));
    network.consensus_caps = Some(crate::ConsensusHandshakeCaps {
        mode: crate::ConsensusMode::Npos,
        proto_version: 1,
        consensus_fingerprint: [0; 32],
        config: crate::ConsensusConfigCaps {
            execution_policy_hash: [0; 32],
            nexus_policy_digest: [0; 32],
            v2_config_fingerprint: [0; 32],
            ivm_gas_schedule_hash: [0; 32],
        },
    });

    for offset in 0_u16..128 {
        let conn_id = 2_000 + u64::from(offset);
        let peer = Peer::new(
            format!("127.0.0.1:{}", 22_000 + offset)
                .parse()
                .expect("churn address"),
            KeyPair::random().public_key().clone(),
        );
        network.incoming_pending.insert(conn_id);
        let (receivers, peer_message_receiver) =
            connect_dummy_peer(&mut network, &peer, conn_id, 0, RelayRole::Disabled);
        assert!(network.peers.contains_key(peer.id()));
        assert!(!receivers.termination_requested());
        assert!(network.current_topology.is_empty());
        assert!(network.address_book.is_empty());
        assert!(network.peer_capabilities.is_empty());

        network.peer_terminated(Terminated {
            peer: Some(peer),
            conn_id,
        });
        drop(peer_message_receiver);
        assert!(network.peers.is_empty());
        assert!(network.incoming_pending.is_empty());
        assert!(network.incoming_active.is_empty());
        assert!(network.retry_backoff.is_empty());
        assert!(network.peer_reputations.inner.is_empty());
    }

    assert!(network.current_topology.is_empty());
    assert!(network.address_book.is_empty());
    assert!(network.peer_capabilities.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn superseded_connection_cannot_deliver_an_already_queued_message() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer_key_pair = KeyPair::random();
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12078),
        peer_key_pair.public_key().clone(),
    );
    let current_conn_id = 78;
    let stale_conn_id = 77;
    let _receivers = dummy_peer_session(&mut network, &peer, current_conn_id, 1);

    let relay = || {
        RelayMessage::new_signed(
            &peer_key_pair,
            RelayTarget::Broadcast,
            DEFAULT_RELAY_TTL,
            Priority::Low,
            DummyMsg,
        )
    };
    network
        .peer_message(PeerMessage::new_for_connection(
            peer.clone(),
            relay(),
            1,
            stale_conn_id,
        ))
        .await;
    assert!(
        !network.last_active.contains_key(peer.id()),
        "a queued predecessor message must be dropped before it mutates peer state"
    );

    network
        .peer_message(PeerMessage::new_for_connection(
            peer.clone(),
            relay(),
            1,
            current_conn_id,
        ))
        .await;
    assert!(
        network.last_active.contains_key(peer.id()),
        "the exact current authenticated tenure must remain serviceable"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn accepted_draining_connection_delivers_reliable_progress_after_replacement() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer_key_pair = KeyPair::random();
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12079),
        peer_key_pair.public_key().clone(),
    );
    let current_conn_id = 80;
    let draining_conn_id = 79;
    let _receivers = progress_test_session_for(
        &mut network,
        peer.id().clone(),
        peer.address().clone(),
        current_conn_id,
        1,
    );
    let relay = RelayMessage::new_signed(
        &peer_key_pair,
        RelayTarget::Broadcast,
        DEFAULT_RELAY_TTL,
        Priority::High,
        DeferredProgressMsg::Lane(9),
    );

    network
        .peer_message(PeerMessage::new_for_connection(
            peer.clone(),
            relay,
            1,
            draining_conn_id,
        ))
        .await;
    assert!(
        network.last_active.contains_key(peer.id()),
        "authenticated progress queued before replacement must survive the connection change"
    );
}

fn trust_skip_count(direction: &str, reason: &str) -> u64 {
    #[cfg(feature = "telemetry")]
    {
        iroha_telemetry::metrics::global_or_default()
            .p2p_trust_gossip_skipped_total
            .get_metric_with_label_values(&[direction, reason])
            .map(|counter| counter.get())
            .unwrap_or(0)
    }
    #[cfg(not(feature = "telemetry"))]
    {
        let _ = (direction, reason);
        trust_gossip_skipped_capability_off_count()
    }
}

#[test]
fn debug_packet_loss_dropper_respects_configured_percent() {
    let mut counter = 0;
    assert!(!debug_packet_loss_should_drop(0, &mut counter));
    assert_eq!(counter, 0, "disabled loss should not advance the counter");

    let mut counter = 0;
    let dropped = (0..100)
        .filter(|_| debug_packet_loss_should_drop(75, &mut counter))
        .count();
    assert_eq!(dropped, 75);
    assert_eq!(counter, 100);

    let mut counter = 0;
    assert!((0..8).all(|_| debug_packet_loss_should_drop(100, &mut counter)));
    assert_eq!(counter, 8);
}

#[test]
fn ip_bucket_v4_groups_by_24() {
    let k1 = ip_bucket_key(IpAddr::from([192, 168, 1, 10]), 24, 64);
    let k2 = ip_bucket_key(IpAddr::from([192, 168, 1, 200]), 24, 64);
    let k3 = ip_bucket_key(IpAddr::from([192, 168, 2, 1]), 24, 64);
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);
}

#[test]
fn token_bucket_allows_burst_then_throttles() {
    let mut tb = TokenBucket::new(10.0, 3.0);
    // Allow immediately up to burst
    assert!(tb.allow());
    assert!(tb.allow());
    assert!(tb.allow());
    // Next one should be throttled without time passing
    assert!(!tb.allow());
}

#[test]
fn topology_update_interval_uses_configured_period() {
    let Some(network) = bare_network() else {
        return;
    };
    assert_eq!(
        network.topology_update_interval,
        iroha_config::parameters::defaults::network::PEER_GOSSIP_PERIOD
    );
}

#[test]
fn topology_tick_interval_ignores_env_override() {
    let configured = Duration::from_millis(500);
    assert_eq!(topology_tick_interval(configured), configured);
}

#[test]
fn connect_startup_delay_clamps_when_before_deadline() {
    let now = tokio::time::Instant::now();
    let delay_until = now + Duration::from_secs(5);
    let when = now + Duration::from_secs(1);
    assert_eq!(apply_connect_startup_delay(when, delay_until), delay_until);
}

#[test]
fn update_topology_respects_startup_delay() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let addr = socket_addr!(127.0.0.1:34567);
    let delay_until = tokio::time::Instant::now() + Duration::from_secs(5);
    network.connect_startup_delay_until = delay_until;
    network.current_topology.insert(peer_id.clone());
    network.current_peers_addresses.push((peer_id, addr));

    network.update_topology();

    assert!(
        !network.pending_connects.is_empty(),
        "pending connects should be scheduled for new topology peers"
    );
    assert!(
        network
            .pending_connects
            .iter()
            .all(|(when, _)| *when >= delay_until),
        "scheduled connect attempts must honor startup delay"
    );
}

#[test]
fn trusted_observers_survive_topology_updates() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let trusted_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut trusted = HashSet::new();
    trusted.insert(trusted_id.clone());
    network.peer_reputations.set_trusted(&trusted);

    network.set_current_topology(UpdateTopology([peer_id.clone()].into_iter().collect()));

    assert!(
        network.current_topology.contains(&peer_id),
        "topology should retain peers from update"
    );
    assert!(
        network.current_topology.contains(&trusted_id),
        "trusted observers should remain connected across topology updates"
    );
}

#[test]
fn topology_larger_than_reliable_target_geometry_is_rejected_atomically() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(2);
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Assist;
    let retained = PeerId::from(KeyPair::random().public_key().clone());
    let retained_hub = PeerId::from(KeyPair::random().public_key().clone());
    network.current_topology.insert(retained.clone());
    network.relay_hub_peer = Some(retained_hub.clone());
    let oversized: HashSet<_> = (0..3)
        .map(|_| PeerId::from(KeyPair::random().public_key().clone()))
        .collect();

    network.set_current_topology(UpdateTopology(oversized));

    assert_eq!(network.current_topology, HashSet::from([retained]));
    assert_eq!(
        network.relay_hub_peer,
        Some(retained_hub),
        "a rejected topology snapshot must not partially clear assist state"
    );
    assert_eq!(network.reliable_actor_target_capacity(), 2);
}

#[test]
fn blocked_a_to_b_drains_old_route_and_suppresses_obsolete_reconnect() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let old_source = Peer::new(
        socket_addr!(127.0.0.1:12101),
        KeyPair::random().public_key().clone(),
    );
    let desired_source = PeerId::from(KeyPair::random().public_key().clone());
    replace_test_authenticated_source_geometry(
        &mut network,
        1,
        Some(HashSet::from([old_source.id().clone()])),
    );
    network.requested_topology = HashSet::from([old_source.id().clone()]);
    network.current_topology = network.requested_topology.clone();
    network
        .current_peers_addresses
        .push((old_source.id().clone(), old_source.address().clone()));
    network
        .pending_connects
        .push((tokio::time::Instant::now(), old_source.clone()));
    network.retry_backoff.insert(
        old_source.id().clone(),
        HashMap::from([(
            old_source.address().to_string(),
            (tokio::time::Instant::now(), Duration::from_secs(1)),
        )]),
    );

    let old_conn_id = 3_101;
    let (old_handle, old_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    insert_dummy_ref_peer(
        &mut network,
        old_source.id().clone(),
        old_source.address().clone(),
        old_conn_id,
        old_handle,
    );
    network.outbound_connections.insert(old_conn_id);
    let old_credits = network
        .inbound_frame_byte_budgets
        .source_credits(old_source.id(), 1)
        .expect("old source count owner");
    let old_tenure = Arc::new(ReliableReplyRouteTenure {
        owner: Arc::clone(&network.reply_route_owner),
        _source_credits: old_credits,
        delivery_peer: old_source.id().clone(),
        connection_id: old_conn_id,
        connection_ordinal: 0,
        source_capacity: 1,
        delivery_active: AtomicBool::new(true),
        reply_writable: AtomicBool::new(true),
        delivery_drain: InboundDeliveryDrain::completed_for_test(),
        termination_seen: AtomicBool::new(false),
    });
    network
        .reply_route_tenures
        .insert(old_conn_id, Arc::clone(&old_tenure));
    let retained_route = NetworkReplyRoute::new(
        PeerId::from(KeyPair::random().public_key().clone()),
        old_tenure,
        0,
    );

    network.set_current_topology(UpdateTopology(HashSet::from([desired_source.clone()])));

    assert!(!network.pending_reply_source_authority.is_empty());
    assert_eq!(
        network.requested_topology,
        HashSet::from([old_source.id().clone()])
    );
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([desired_source.clone()]))
    );
    assert!(
        !network
            .inbound_frame_byte_budgets
            .protected_source_geometry_fits()
    );
    assert!(old_receivers.termination_requested());
    assert!(!network.peers.contains_key(old_source.id()));
    assert!(network.pending_connects.is_empty());
    assert!(!network.retry_backoff.contains_key(old_source.id()));
    assert!(
        network
            .inbound_frame_byte_budgets
            .source_credits(&desired_source, 1)
            .is_none(),
        "B cannot publish while A's retained route still owns the only source slot"
    );

    // `request_termination` is only the writer-side signal. Model the
    // peer task's exact terminal notice as well so the actor can retire
    // its tenure while the independently retained route keeps A's source
    // owner charged until the final local capability is dropped.
    network.peer_terminated(Terminated {
        peer: Some(old_source.clone()),
        conn_id: old_conn_id,
    });
    assert!(!retained_route.is_active());
    assert!(!network.reply_route_tenures.contains_key(&old_conn_id));

    let reconnect_conn_id = 3_102;
    network.outbound_connections.insert(reconnect_conn_id);
    let (reconnect_receivers, mut reconnect_receiver) = connect_dummy_peer(
        &mut network,
        &old_source,
        reconnect_conn_id,
        1,
        RelayRole::Disabled,
    );
    assert!(reconnect_receivers.termination_requested());
    assert!(matches!(
        reconnect_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    network.peer_terminated(Terminated {
        peer: Some(old_source.clone()),
        conn_id: reconnect_conn_id,
    });
    assert!(
        !network.retry_backoff.contains_key(old_source.id()),
        "the obsolete outbound attempt cannot recreate A's redial state"
    );

    drop(retained_route);
    assert!(network.retry_pending_reply_source_authority());
    assert!(network.pending_reply_source_authority.is_empty());
    assert_eq!(
        network.requested_topology,
        HashSet::from([desired_source.clone()])
    );
    assert!(network.current_topology.contains(&desired_source));
    assert!(
        network
            .inbound_frame_byte_budgets
            .protected_source_geometry_fits()
    );
}

#[test]
fn a_to_b_to_a_source_authority_commits_only_newest_snapshot() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let source_a = PeerId::from(KeyPair::random().public_key().clone());
    let source_b = PeerId::from(KeyPair::random().public_key().clone());
    replace_test_authenticated_source_geometry(
        &mut network,
        1,
        Some(HashSet::from([source_a.clone()])),
    );
    network.requested_topology = HashSet::from([source_a.clone()]);
    network.current_topology = network.requested_topology.clone();
    let retained_a = network
        .inbound_frame_byte_budgets
        .source_credits(&source_a, 1)
        .expect("A owns the sole source slot");

    network.set_current_topology(UpdateTopology(HashSet::from([source_b.clone()])));
    assert!(!network.pending_reply_source_authority.is_empty());
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([source_b.clone()]))
    );

    network.set_current_topology(UpdateTopology(HashSet::from([source_a.clone()])));
    assert!(network.pending_reply_source_authority.is_empty());
    assert_eq!(
        network.requested_topology,
        HashSet::from([source_a.clone()])
    );
    assert_eq!(network.current_topology, HashSet::from([source_a.clone()]));
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([source_a]))
    );
    assert!(
        network
            .inbound_frame_byte_budgets
            .protected_source_geometry_fits()
    );
    drop(retained_a);
}

#[test]
fn impossible_source_authority_snapshot_preserves_last_valid_projection() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let retained = PeerId::from(KeyPair::random().public_key().clone());
    let overflow_a = PeerId::from(KeyPair::random().public_key().clone());
    let overflow_b = PeerId::from(KeyPair::random().public_key().clone());
    replace_test_authenticated_source_geometry(
        &mut network,
        1,
        Some(HashSet::from([retained.clone()])),
    );
    network.requested_topology = HashSet::from([retained.clone()]);
    network.current_topology = network.requested_topology.clone();

    network.set_current_topology(UpdateTopology(HashSet::from([overflow_a, overflow_b])));

    assert!(network.pending_reply_source_authority.is_empty());
    assert_eq!(
        network.requested_topology,
        HashSet::from([retained.clone()])
    );
    assert_eq!(network.current_topology, HashSet::from([retained.clone()]));
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([retained]))
    );
}

#[test]
fn assist_hub_refresh_above_reliable_geometry_is_rejected_atomically() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Assist;
    let validator = PeerId::from(KeyPair::random().public_key().clone());
    let hub = PeerId::from(KeyPair::random().public_key().clone());
    let hub_addr = socket_addr!(127.0.0.1:12092);
    network.current_topology.insert(validator.clone());
    network.relay_hub_addresses.push(hub_addr.clone());
    network
        .current_peers_addresses
        .push((hub.clone(), hub_addr));
    network.relay_trusted_peers.insert(hub);

    network.update_topology();

    assert_eq!(network.current_topology, HashSet::from([validator]));
    assert!(
        network.relay_hub_peer.is_none(),
        "a rejected assist refresh must not install only the hub half of the transition"
    );
}

#[test]
fn configured_hub_handoff_waits_for_retained_old_source_and_commits_on_reconnect() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;
    let hub_a = Peer::new(
        socket_addr!(127.0.0.1:12111),
        KeyPair::random().public_key().clone(),
    );
    let hub_b = Peer::new(
        socket_addr!(127.0.0.1:12112),
        KeyPair::random().public_key().clone(),
    );
    replace_test_authenticated_source_geometry(
        &mut network,
        1,
        Some(HashSet::from([hub_a.id().clone()])),
    );
    network.relay_trusted_peers = HashSet::from([hub_a.id().clone(), hub_b.id().clone()]);
    network.relay_hub_peer = Some(hub_a.id().clone());
    network.current_topology = HashSet::from([hub_a.id().clone()]);
    network
        .current_peers_addresses
        .push((hub_b.id().clone(), hub_b.address().clone()));

    let hub_a_conn_id = 3_111;
    let _hub_a_receivers = dummy_peer_session(&mut network, &hub_a, hub_a_conn_id, 1);
    network
        .peers
        .get_mut(hub_a.id())
        .expect("hub A peer")
        .relay_role = RelayRole::Hub;
    network.outbound_connections.insert(hub_a_conn_id);
    let hub_a_credits = network
        .inbound_frame_byte_budgets
        .source_credits(hub_a.id(), 1)
        .expect("hub A source owner");
    let hub_a_tenure = Arc::new(ReliableReplyRouteTenure {
        owner: Arc::clone(&network.reply_route_owner),
        _source_credits: hub_a_credits,
        delivery_peer: hub_a.id().clone(),
        connection_id: hub_a_conn_id,
        connection_ordinal: 0,
        source_capacity: 1,
        delivery_active: AtomicBool::new(true),
        reply_writable: AtomicBool::new(true),
        delivery_drain: InboundDeliveryDrain::completed_for_test(),
        termination_seen: AtomicBool::new(false),
    });
    network
        .reply_route_tenures
        .insert(hub_a_conn_id, Arc::clone(&hub_a_tenure));
    let retained_hub_a_route = NetworkReplyRoute::new(
        PeerId::from(KeyPair::random().public_key().clone()),
        hub_a_tenure,
        0,
    );
    network.peer_terminated(Terminated {
        peer: Some(hub_a.clone()),
        conn_id: hub_a_conn_id,
    });
    assert!(network.retry_backoff.contains_key(hub_a.id()));
    assert!(!network.peers.contains_key(hub_a.id()));
    assert!(network.is_configured_hub_peer(&hub_b, RelayRole::Hub));

    let first_b_conn_id = 3_112;
    network.incoming_pending.insert(first_b_conn_id);
    let (first_b_receivers, mut first_b_receiver) =
        connect_dummy_peer(&mut network, &hub_b, first_b_conn_id, 0, RelayRole::Hub);
    assert!(first_b_receivers.termination_requested());
    assert!(matches!(
        first_b_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    assert_eq!(
        network.pending_configured_hub_source,
        Some(hub_b.id().clone())
    );
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([hub_b.id().clone()]))
    );
    assert!(
        !network
            .inbound_frame_byte_budgets
            .protected_source_geometry_fits()
    );
    assert!(
        !network.retry_backoff.contains_key(hub_a.id()),
        "staging B retires the stale A redial state"
    );
    network.peer_terminated(Terminated {
        peer: Some(hub_b.clone()),
        conn_id: first_b_conn_id,
    });
    assert!(network.retry_backoff.contains_key(hub_b.id()));

    let replayed_a_conn_id = 3_114;
    network.incoming_pending.insert(replayed_a_conn_id);
    let (replayed_a_receivers, mut replayed_a_receiver) =
        connect_dummy_peer(&mut network, &hub_a, replayed_a_conn_id, 1, RelayRole::Hub);
    assert!(replayed_a_receivers.termination_requested());
    assert!(matches!(
        replayed_a_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    assert_eq!(
        network.pending_configured_hub_source,
        Some(hub_b.id().clone())
    );
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([hub_b.id().clone()]))
    );
    assert!(!network.peers.contains_key(hub_a.id()));
    network.peer_terminated(Terminated {
        peer: Some(hub_a.clone()),
        conn_id: replayed_a_conn_id,
    });
    assert!(
        !network.retry_backoff.contains_key(hub_a.id()),
        "an obsolete authenticated A replay cannot recreate A's redial state"
    );

    drop(retained_hub_a_route);
    assert!(
        network
            .inbound_frame_byte_budgets
            .protected_source_geometry_fits()
    );

    let second_b_conn_id = 3_113;
    network.incoming_pending.insert(second_b_conn_id);
    let (second_b_receivers, mut second_b_receiver) =
        connect_dummy_peer(&mut network, &hub_b, second_b_conn_id, 1, RelayRole::Hub);
    assert!(second_b_receiver.try_recv().is_ok());
    assert!(!second_b_receivers.termination_requested());
    assert_eq!(network.pending_configured_hub_source, None);
    assert_eq!(network.relay_hub_peer, Some(hub_b.id().clone()));
    assert_eq!(
        network.current_topology,
        HashSet::from([hub_b.id().clone()])
    );
    assert_eq!(network.peers[hub_b.id()].conn_id, second_b_conn_id);
    assert!(
        network
            .inbound_frame_byte_budgets
            .protected_source_geometry_fits()
    );
}

#[test]
fn peer_capability_snapshot_replaces_prior_state() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let omitted_peer = PeerId::from(KeyPair::random().public_key().clone());
    let retained_peer = PeerId::from(KeyPair::random().public_key().clone());
    let outside_topology = PeerId::from(KeyPair::random().public_key().clone());
    let self_id = network.self_id.clone();
    network.current_topology = HashSet::from([omitted_peer.clone(), retained_peer.clone()]);
    network.peer_capabilities.insert(
        omitted_peer.clone(),
        message::PeerTransportCapabilities {
            scion_supported: true,
        },
    );
    network.peer_capabilities.insert(
        retained_peer.clone(),
        message::PeerTransportCapabilities {
            scion_supported: false,
        },
    );

    network.set_peer_capabilities(message::UpdatePeerCapabilities(vec![
        (
            retained_peer.clone(),
            message::PeerTransportCapabilities {
                scion_supported: true,
            },
        ),
        (
            outside_topology.clone(),
            message::PeerTransportCapabilities {
                scion_supported: true,
            },
        ),
        (
            self_id,
            message::PeerTransportCapabilities {
                scion_supported: true,
            },
        ),
    ]));

    assert_eq!(
        network.peer_capabilities,
        HashMap::from([
            (
                retained_peer,
                message::PeerTransportCapabilities {
                    scion_supported: true,
                },
            ),
            (
                outside_topology.clone(),
                message::PeerTransportCapabilities {
                    scion_supported: true,
                },
            ),
        ])
    );
    assert!(!network.peer_capabilities.contains_key(&omitted_peer));
    assert!(network.peer_capabilities.contains_key(&outside_topology));

    network.set_peer_capabilities(message::UpdatePeerCapabilities(Vec::new()));
    assert!(network.peer_capabilities.is_empty());
}

#[test]
fn peer_capability_snapshot_is_independent_of_topology_order() {
    let Some(mut caps_first) = bare_network() else {
        return;
    };
    let Some(mut topology_first) = bare_network() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let capabilities = message::PeerTransportCapabilities {
        scion_supported: true,
    };
    let caps_update = || message::UpdatePeerCapabilities(vec![(peer_id.clone(), capabilities)]);
    let topology_update = || message::UpdateTopology(HashSet::from([peer_id.clone()]));

    caps_first.set_peer_capabilities(caps_update());
    caps_first.set_current_topology(topology_update());

    topology_first.set_current_topology(topology_update());
    topology_first.set_peer_capabilities(caps_update());

    let expected = HashMap::from([(peer_id.clone(), capabilities)]);
    assert_eq!(caps_first.peer_capabilities, expected);
    assert_eq!(topology_first.peer_capabilities, expected);

    caps_first.set_current_topology(message::UpdateTopology(HashSet::new()));
    assert_eq!(
        caps_first.peer_capabilities, expected,
        "an independently ordered topology snapshot must not erase the latest capability snapshot"
    );
}

#[test]
fn empty_topology_does_not_add_trusted_observers() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let trusted_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut trusted = HashSet::new();
    trusted.insert(trusted_id);
    network.peer_reputations.set_trusted(&trusted);

    network.set_current_topology(UpdateTopology(HashSet::new()));

    assert!(
        network.current_topology.is_empty(),
        "empty topology updates should remain empty even with trusted observers"
    );
}

#[test]
fn process_pending_connects_respects_startup_delay() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let addr = socket_addr!(127.0.0.1:45678);
    let delay_until = tokio::time::Instant::now() + Duration::from_secs(5);
    network.connect_startup_delay_until = delay_until;
    network.current_topology.insert(peer_id.clone());
    network
        .pending_connects
        .push((tokio::time::Instant::now(), Peer::new(addr, peer_id)));

    network.process_pending_connects();

    assert!(
        network.connecting_peers.is_empty(),
        "startup delay should prevent immediate dial attempts"
    );
    assert_eq!(
        network.pending_connects.len(),
        1,
        "connect attempt should be rescheduled"
    );
    assert!(
        network.pending_connects[0].0 >= delay_until,
        "rescheduled connect should honor startup delay"
    );
}

#[test]
fn process_pending_connects_never_exceeds_the_total_inflight_cap() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    let occupied = Peer::new(
        socket_addr!(127.0.0.1:45679),
        PeerId::from(KeyPair::random().public_key().clone()),
    );
    network.connecting_peers.insert(91, occupied);

    let due = Peer::new(
        socket_addr!(127.0.0.1:45680),
        PeerId::from(KeyPair::random().public_key().clone()),
    );
    network.current_topology.insert(due.id().clone());
    network
        .pending_connects
        .push((tokio::time::Instant::now(), due.clone()));

    network.process_pending_connects();

    assert_eq!(
        network.connecting_peers.len(),
        1,
        "a due outbound dial must not create a second in-flight connection"
    );
    assert!(
        network
            .pending_connects
            .iter()
            .any(|(_, pending)| { pending.id() == due.id() && pending.address() == due.address() }),
        "the capped dial must remain fairly scheduled for a later free slot"
    );
}

#[test]
fn immediate_reconnect_respects_the_total_inflight_cap_and_stays_scheduled() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    let occupied = Peer::new(
        socket_addr!(127.0.0.1:45681),
        PeerId::from(KeyPair::random().public_key().clone()),
    );
    network.connecting_peers.insert(92, occupied);

    let target_id = PeerId::from(KeyPair::random().public_key().clone());
    let target_addr = socket_addr!(127.0.0.1:45682);
    network.current_topology.insert(target_id.clone());
    network
        .current_peers_addresses
        .push((target_id.clone(), target_addr.clone()));

    assert!(network.trigger_reconnect_for_peer(&target_id));
    assert_eq!(
        network.connecting_peers.len(),
        1,
        "a missing-session reconnect must not bypass the total cap"
    );
    assert!(network.is_scheduled(&target_id, &target_addr));
}

#[test]
fn deferred_queue_preserves_order_and_connection_bindings() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new(8, usize::MAX, Duration::from_secs(1));

    let outcome_one = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::Low,
        message::Topic::Other,
        Some(11),
        now,
    );
    let outcome_two = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::High,
        message::Topic::Other,
        Some(12),
        now + Duration::from_millis(1),
    );
    let outcome_three = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::Low,
        message::Topic::Other,
        None,
        now + Duration::from_millis(2),
    );
    let accepted = DeferredEnqueueOutcome {
        expired: 0,
        overflow: 0,
        enqueued: true,
    };
    assert_eq!(outcome_one, accepted);
    assert_eq!(outcome_two, accepted);
    assert_eq!(outcome_three, accepted);

    let (queued, expired) = queue.take_peer(&peer_id, now + Duration::from_millis(3));
    assert_eq!(expired, 0);
    let observed_connection_bindings: Vec<Option<ConnectionId>> = queued
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    assert_eq!(observed_connection_bindings, vec![Some(11), Some(12), None]);
}

#[test]
fn deferred_wire_counting_distinguishes_exact_maximum_from_failure() {
    assert_eq!(
        admitted_deferred_wire_bytes(Ok(usize::MAX), usize::MAX),
        Some(usize::MAX),
        "an exact representable maximum is not an error sentinel"
    );
    assert_eq!(
        admitted_deferred_wire_bytes(Err(ncore::Error::LengthMismatch), usize::MAX),
        None,
        "counting failure must be rejected even at maximum configuration"
    );
    assert_eq!(
        admitted_deferred_wire_bytes(Ok(usize::MAX), usize::MAX - 1),
        None,
        "a successfully counted oversized frame is rejected"
    );
}

#[test]
fn deferred_progress_never_displaces_safety_and_still_preserves_fifo_rank() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue = DeferredPeerFrameQueue::<RouteMsg>::new(1, usize::MAX, Duration::from_secs(1));

    let _ = queue_route(
        &mut queue,
        &peer_id,
        Priority::High,
        RouteMsg::Lane,
        message::Topic::ConsensusSafety,
        Some(100),
        now,
    );
    for connection_id in 1..=8 {
        let outcome = queue_route(
            &mut queue,
            &peer_id,
            Priority::High,
            RouteMsg::Lane,
            message::Topic::Consensus,
            Some(connection_id),
            now + Duration::from_millis(connection_id),
        );
        assert_eq!(
            outcome.enqueued, false,
            "ordinary progress must never discard an already admitted safety witness"
        );
    }

    let (queued, expired) = queue.take_peer(&peer_id, now + Duration::from_millis(20));
    assert_eq!(expired, 0);
    let observed: Vec<_> = queued
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    assert_eq!(observed, vec![Some(100)]);

    for connection_id in 1..=8 {
        let outcome = queue_route(
            &mut queue,
            &peer_id,
            Priority::High,
            RouteMsg::Lane,
            message::Topic::Consensus,
            Some(connection_id),
            now + Duration::from_millis(20 + connection_id),
        );
        assert_eq!(
            outcome.enqueued,
            connection_id == 1,
            "later progress cannot evict its admitted FIFO predecessor"
        );
    }
    assert_eq!(queue.by_peer[&peer_id].len(), 1);
    assert_eq!(
        queue.by_peer[&peer_id]
            .front()
            .map(|entry| entry.bound_connection_id),
        Some(Some(1))
    );
}

#[test]
fn deferred_bulk_flood_reserves_lane_and_safety_count_slots() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue = DeferredPeerFrameQueue::<RouteMsg>::new(6, usize::MAX, Duration::from_secs(1));

    let admitted_bulk = (0..64)
        .filter(|connection_id| {
            queue_route(
                &mut queue,
                &peer_id,
                Priority::High,
                RouteMsg::Lane,
                message::Topic::ConsensusChunk,
                Some(*connection_id),
                now + Duration::from_millis(*connection_id),
            )
            .enqueued
        })
        .count();
    assert_eq!(admitted_bulk, 4);
    assert!(
        queue_route(
            &mut queue,
            &peer_id,
            Priority::High,
            RouteMsg::Lane,
            message::Topic::Consensus,
            Some(100),
            now + Duration::from_millis(100),
        )
        .enqueued,
        "bulk progress must leave an isolated lane slot"
    );
    assert!(
        queue_route(
            &mut queue,
            &peer_id,
            Priority::High,
            RouteMsg::Lane,
            message::Topic::ConsensusSafety,
            Some(101),
            now + Duration::from_millis(101),
        )
        .enqueued,
        "bulk progress must leave an isolated safety slot"
    );
}

#[test]
fn deferred_safety_cannot_borrow_the_ordinary_progress_reserve() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let wire_bytes = crate::peer::checked_data_message_wire_len(&dummy_relay_frame(
        peer_id.clone(),
        &peer_id,
        Priority::High,
    ))
    .expect("test frame wire length must be representable");
    let total_bytes = wire_bytes
        .checked_mul(2)
        .expect("two test frames must fit in usize");
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new_with_total(
        4,
        usize::MAX,
        total_bytes,
        wire_bytes,
        0,
        Duration::from_secs(1),
    )
    .expect("test deferred geometry must be valid");

    assert!(
        queue_dummy(
            &mut queue,
            &peer_id,
            Priority::High,
            message::Topic::ConsensusSafety,
            Some(1),
            now + Duration::from_millis(1),
        )
        .enqueued
    );
    assert!(
        !queue_dummy(
            &mut queue,
            &peer_id,
            Priority::High,
            message::Topic::ConsensusSafety,
            Some(2),
            now + Duration::from_millis(2),
        )
        .enqueued,
        "safety must not borrow the disjoint ordinary progress reserve"
    );

    let progress = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::High,
        message::Topic::BlockSync,
        Some(3),
        now + Duration::from_millis(3),
    );
    assert!(progress.enqueued);
    assert_eq!(progress.overflow, 0);
    assert_eq!(queue.safety_by_peer[&peer_id].len(), 1);
    assert_eq!(queue.by_peer[&peer_id].len(), 1);
    assert_eq!(
        queue.safety_by_peer[&peer_id]
            .front()
            .map(|entry| entry.bound_connection_id),
        Some(Some(1)),
        "the admitted safety witness must coexist with ordinary progress"
    );
    assert_eq!(
        queue.by_peer[&peer_id]
            .front()
            .map(|entry| entry.bound_connection_id),
        Some(Some(3))
    );
}

#[test]
fn deferred_consensus_safety_displaces_only_non_progress_ordinary_work() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new(1, usize::MAX, Duration::from_secs(1));

    assert!(
        queue_dummy(
            &mut queue,
            &peer_id,
            Priority::Low,
            message::Topic::Other,
            Some(1),
            now,
        )
        .enqueued
    );
    let safety = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::Low,
        message::Topic::ConsensusSafety,
        Some(2),
        now + Duration::from_millis(1),
    );
    assert!(safety.enqueued);
    assert_eq!(safety.overflow, 1);
    assert!(!queue.by_peer.contains_key(&peer_id));
    assert_eq!(queue.safety_by_peer[&peer_id].len(), 1);

    let (queued, expired) = queue.take_peer(&peer_id, now + Duration::from_millis(2));
    assert_eq!(expired, 0);
    assert_eq!(
        queued
            .iter()
            .map(|entry| entry.bound_connection_id)
            .collect::<Vec<_>>(),
        vec![Some(2)]
    );
}

#[test]
fn deferred_high_gossip_cannot_evict_a_safety_witness() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new(1, usize::MAX, Duration::from_secs(1));

    assert!(
        queue_dummy(
            &mut queue,
            &peer_id,
            Priority::High,
            message::Topic::ConsensusSafety,
            Some(1),
            now,
        )
        .enqueued
    );
    assert!(
        !queue_dummy(
            &mut queue,
            &peer_id,
            Priority::High,
            message::Topic::TxGossip,
            Some(2),
            now + Duration::from_millis(1),
        )
        .enqueued,
        "caller-selected priority must not turn gossip into protected progress"
    );
    assert_eq!(
        queue.safety_by_peer[&peer_id]
            .front()
            .map(|entry| entry.bound_connection_id),
        Some(Some(1))
    );
}

#[test]
fn deferred_safety_service_rank_is_bounded_before_ordinary_progress() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue = DeferredPeerFrameQueue::<DummyMsg>::new(16, usize::MAX, Duration::from_secs(1));

    for generation in 1..=8 {
        assert!(
            queue_dummy(
                &mut queue,
                &peer_id,
                Priority::High,
                message::Topic::ConsensusSafety,
                Some(generation),
                now + Duration::from_millis(generation),
            )
            .enqueued
        );
    }
    assert!(
        queue_dummy(
            &mut queue,
            &peer_id,
            Priority::High,
            message::Topic::BlockSync,
            Some(99),
            now + Duration::from_millis(9),
        )
        .enqueued
    );

    let (mut ordered, expired) = queue.take_peer(&peer_id, now + Duration::from_millis(10));
    assert_eq!(expired, 0);
    assert_eq!(
        ordered[DEFERRED_SAFETY_BURST_MAX as usize].bound_connection_id,
        Some(99)
    );

    // Persisting the exact debt across a backpressured flush makes the
    // ordinary witness first on the next attempt; a new safety arrival
    // cannot reset its rank.
    for _ in 0..DEFERRED_SAFETY_BURST_MAX {
        let served = ordered.pop_front().expect("bounded safety predecessor");
        assert!(matches!(served.topic, message::Topic::ConsensusSafety));
        queue.note_served(&peer_id, message::Topic::ConsensusSafety);
    }
    queue.restore_peer(peer_id.clone(), ordered);
    let (ordered_again, _) = queue.take_peer(&peer_id, now + Duration::from_millis(11));
    assert_eq!(
        ordered_again
            .front()
            .and_then(|entry| entry.bound_connection_id),
        Some(99)
    );
}

#[test]
fn topology_removal_cancels_every_deferred_owner_for_removed_peer() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };
    let retained_peer = PeerId::from(KeyPair::random().public_key().clone());
    let removed_peer = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let _ = defer_dummy_frame(
        &mut network,
        &retained_peer,
        Priority::High,
        message::Topic::Other,
        None,
        now,
    );
    let _ = defer_dummy_frame(
        &mut network,
        &removed_peer,
        Priority::High,
        message::Topic::Other,
        None,
        now,
    );
    let _ = defer_dummy_frame(
        &mut network,
        &removed_peer,
        Priority::High,
        message::Topic::ConsensusSafety,
        None,
        now,
    );

    network.set_current_topology(UpdateTopology(HashSet::from([retained_peer.clone()])));

    assert!(
        network
            .deferred_send_queue
            .by_peer
            .contains_key(&retained_peer)
    );
    assert!(
        !network
            .deferred_send_queue
            .by_peer
            .contains_key(&removed_peer)
    );
    assert!(
        !network
            .deferred_send_queue
            .safety_by_peer
            .contains_key(&removed_peer),
        "explicit topology removal is the cancellation witness for progress owned by that target"
    );
    let retained_bytes = DeferredPeerFrameQueue::retained_wire_bytes(
        &network.deferred_send_queue.by_peer[&retained_peer],
    )
    .expect("retained topology queue bytes");
    let aggregate = &network.deferred_send_queue.aggregate_budget;
    assert_eq!(aggregate.retained_total(), retained_bytes);
    assert_eq!(aggregate.retained_ordinary(), retained_bytes);
}

#[test]
fn deferred_queue_ttl_and_cap_drop_oldest_deterministically() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue =
        DeferredPeerFrameQueue::<DummyMsg>::new(2, usize::MAX, Duration::from_millis(5));

    let outcome_one = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::Low,
        message::Topic::Other,
        Some(1),
        now,
    );
    let outcome_two = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::Low,
        message::Topic::Other,
        Some(2),
        now + Duration::from_millis(1),
    );
    let outcome_three = queue_dummy(
        &mut queue,
        &peer_id,
        Priority::Low,
        message::Topic::Other,
        Some(3),
        now + Duration::from_millis(2),
    );
    assert_eq!(outcome_one.overflow, 0);
    assert_eq!(outcome_two.overflow, 0);
    assert_eq!(
        outcome_three.overflow, 1,
        "queue cap should evict oldest entry"
    );

    let (queued_before_ttl, expired_before_ttl) =
        queue.take_peer(&peer_id, now + Duration::from_millis(3));
    assert_eq!(expired_before_ttl, 0);
    let kept_connection_bindings: Vec<Option<ConnectionId>> = queued_before_ttl
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    assert_eq!(kept_connection_bindings, vec![Some(2), Some(3)]);

    let mut ttl_queue =
        DeferredPeerFrameQueue::<DummyMsg>::new(2, usize::MAX, Duration::from_millis(5));
    let _ = queue_dummy(
        &mut ttl_queue,
        &peer_id,
        Priority::Low,
        message::Topic::Other,
        Some(9),
        now,
    );
    let (queued_after_ttl, expired_after_ttl) =
        ttl_queue.take_peer(&peer_id, now + Duration::from_millis(20));
    assert_eq!(queued_after_ttl.len(), 0);
    assert_eq!(
        expired_after_ttl, 1,
        "expired entries should be dropped on flush"
    );
}

#[test]
fn deferred_progress_survives_ttl_but_explicit_peer_removal_cancels_it() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mut queue =
        DeferredPeerFrameQueue::<RouteMsg>::new(3, usize::MAX, Duration::from_millis(5));
    let frame = RelayMessage::new(
        peer_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        RouteMsg::Lane,
    );
    assert!(
        queue
            .enqueue(
                peer_id.clone(),
                frame,
                message::Topic::Consensus,
                Some(7),
                now,
            )
            .enqueued
    );

    let (retained, expired) = queue.take_peer(&peer_id, now + Duration::from_secs(60));
    assert_eq!(expired, 0);
    assert_eq!(retained.len(), 1);
    assert_eq!(
        retained.front().and_then(|entry| entry.bound_connection_id),
        Some(7)
    );
    queue.restore_peer(peer_id.clone(), retained);
    assert_eq!(queue.remove_peer(&peer_id), 1);
    let (cancelled, expired) = queue.take_peer(&peer_id, now + Duration::from_secs(61));
    assert_eq!(expired, 0);
    assert!(cancelled.is_empty());
}

#[test]
fn deferred_queue_byte_cap_drops_oldest_and_rejects_oversized_newest() {
    let _guard = deferred_send_test_guard();
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let mk_frame = |body_len: usize| {
        RelayMessage::new(
            peer_id.clone(),
            RelayTarget::Direct(peer_id.clone()),
            DEFAULT_RELAY_TTL,
            Priority::Low,
            vec![7; body_len],
        )
    };

    let sample_frame = mk_frame(32);
    let sample_bytes = crate::frame_queue_charge(crate::peer::data_message_wire_len(&sample_frame))
        .expect("deferred fixture stream charge");
    let mut queue = DeferredPeerFrameQueue::<Vec<u8>>::new(
        8,
        sample_bytes.saturating_mul(2),
        Duration::from_secs(1),
    );

    let outcome_one = queue.enqueue(
        peer_id.clone(),
        sample_frame,
        message::Topic::Other,
        Some(1),
        now,
    );
    let outcome_two = queue.enqueue(
        peer_id.clone(),
        mk_frame(32),
        message::Topic::Other,
        Some(2),
        now + Duration::from_millis(1),
    );
    let outcome_three = queue.enqueue(
        peer_id.clone(),
        mk_frame(32),
        message::Topic::Other,
        Some(3),
        now + Duration::from_millis(2),
    );
    assert_eq!(outcome_one.overflow, 0);
    assert_eq!(outcome_two.overflow, 0);
    assert_eq!(
        outcome_three.overflow, 1,
        "byte cap should evict the oldest queued frame"
    );

    let (queued, expired) = queue.take_peer(&peer_id, now + Duration::from_millis(3));
    assert_eq!(expired, 0);
    let kept_connection_bindings: Vec<Option<ConnectionId>> = queued
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    assert_eq!(kept_connection_bindings, vec![Some(2), Some(3)]);
    assert!(
        DeferredPeerFrameQueue::retained_wire_bytes(&queued)
            .is_some_and(|retained| retained <= sample_bytes.saturating_mul(2)),
        "retained bytes should stay within the configured cap"
    );

    let mut oversized_queue =
        DeferredPeerFrameQueue::<Vec<u8>>::new(8, sample_bytes, Duration::from_secs(1));
    let _ = oversized_queue.enqueue(
        peer_id.clone(),
        mk_frame(32),
        message::Topic::Other,
        Some(7),
        now,
    );
    let large_frame = mk_frame(1024);
    let large_bytes = crate::frame_queue_charge(crate::peer::data_message_wire_len(&large_frame))
        .expect("large deferred fixture stream charge");
    assert!(
        large_bytes > sample_bytes,
        "test must exercise a single frame larger than the byte cap"
    );
    let oversized_outcome = oversized_queue.enqueue(
        peer_id.clone(),
        large_frame,
        message::Topic::Other,
        Some(8),
        now + Duration::from_millis(1),
    );
    assert_eq!(
        oversized_outcome,
        DeferredEnqueueOutcome {
            expired: 0,
            overflow: 1,
            enqueued: false,
        },
        "a frame larger than the byte cap must be rejected"
    );
    let (oversized_queued, oversized_expired) =
        oversized_queue.take_peer(&peer_id, now + Duration::from_millis(2));
    assert_eq!(oversized_expired, 0);
    assert_eq!(oversized_queued.len(), 1);
    assert_eq!(oversized_queued[0].bound_connection_id, Some(7));
    assert!(oversized_queued[0].wire_bytes <= sample_bytes);

    let fresh_peer = PeerId::from(KeyPair::random().public_key().clone());
    let fresh_outcome = oversized_queue.enqueue(
        fresh_peer.clone(),
        mk_frame(1024),
        message::Topic::ConsensusSafety,
        None,
        now + Duration::from_millis(3),
    );
    assert!(!fresh_outcome.enqueued);
    assert!(
        !oversized_queue.safety_by_peer.contains_key(&fresh_peer),
        "rejecting an oversized safety frame must not allocate peer queue state"
    );
}
