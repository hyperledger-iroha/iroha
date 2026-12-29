#[test]
fn relay_keeps_direct_hub_posts_out_of_hub_reroute() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;

    let hub_addr = socket_addr!(127.0.0.1:205);
    let hub_id = PeerId::from(KeyPair::random().public_key().clone());

    network.relay_hub_addresses.push(hub_addr.clone());
    network
        .current_peers_addresses
        .push((hub_id.clone(), hub_addr));
    network.current_topology.insert(hub_id.clone());

    assert_eq!(
        network.relay_route_for_unconnected_post_target(&hub_id),
        None,
        "posts addressed to the hub itself should stay on the direct path"
    );
}

#[test]
fn clear_low_buckets_removes_entries() {
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut low = HashMap::new();
    let mut low_bytes = HashMap::new();
    low.insert(peer_id.clone(), TokenBucket::new(1.0, 1.0));
    low_bytes.insert(peer_id.clone(), TokenBucket::new(1.0, 1.0));

    // Exercise the helper without requiring a full network instance.
    let Some(mut network) = bare_network() else {
        return;
    };
    network.low_buckets = low;
    network.low_bytes_buckets = low_bytes;
    network.clear_low_buckets(&peer_id);

    assert!(
        !network.low_buckets.contains_key(&peer_id),
        "per-peer token bucket should be removed"
    );
    assert!(
        !network.low_bytes_buckets.contains_key(&peer_id),
        "per-peer byte bucket should be removed"
    );
}

#[test]
fn reliable_subscriber_is_single_consumer_under_clone_budget_pressure() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let (first_tx, mut first_rx) = mpsc::channel(1);
    let (overlap_tx, mut overlap_rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(first_tx, SubscriberFilter::All, 1));
    network.subscribe_to_peers_messages(Subscriber::new(overlap_tx, SubscriberFilter::All, 1));
    assert_eq!(
        network.subscribers_to_peers_messages.len(),
        1,
        "overlapping reliable filters must never create a fan-out clone obligation"
    );

    let peer = Peer::new(
        socket_addr!(127.0.0.1:2122),
        KeyPair::random().public_key().clone(),
    );
    let budget = SharedByteBudget::new(1, 0).expect("one-copy dispatch budget");
    let msg = PeerMessage::new_dispatch_retained_for_test(
        peer,
        DeferredProgressMsg::Lane(41),
        1,
        Arc::clone(&budget),
    );
    assert_eq!(budget.retained_total(), 1);
    assert!(
        msg.try_clone_retained().is_none(),
        "the adversarial fixture leaves no bytes for a second retained copy"
    );
    network.dispatch_to_subscribers(msg);

    let received = first_rx
        .try_recv()
        .expect("the first reliable owner receives the exact original");
    assert_eq!(received.payload, DeferredProgressMsg::Lane(41));
    assert!(matches!(
        overlap_rx.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
    assert_eq!(budget.retained_total(), 1);
    drop(received);
    assert_eq!(budget.retained_total(), 0);
}

#[test]
fn reliable_delivery_waits_for_its_route_subscriber() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:2126),
        KeyPair::random().public_key().clone(),
    );

    network.dispatch_to_subscribers(progress_message(peer, DeferredProgressMsg::BlockSync(17)));
    assert_eq!(network.unrouted_reliable_deliveries.len(), 1);

    let (tx, mut rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 1));

    assert_eq!(
        rx.try_recv().expect("retained route delivery").payload,
        DeferredProgressMsg::BlockSync(17)
    );
    assert!(network.unrouted_reliable_deliveries.is_empty());
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn closed_reliable_subscriber_transfers_actor_pending_backlog_to_replacement() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:2127),
        KeyPair::random().public_key().clone(),
    );
    let (first_tx, first_rx) = mpsc::channel(1);
    first_tx
        .try_send(progress_message(
            peer.clone(),
            DeferredProgressMsg::BlockSync(0),
        ))
        .expect("prefill first subscriber channel");
    // Tag 0 already crossed the actor/subscriber ownership boundary. This
    // regression covers only the actor-side pending suffix; consumer ACK
    // tracking for an item inside a closed subscriber channel remains a
    // separate durable-retransmission obligation.
    network.subscribe_to_peers_messages(Subscriber::new(first_tx, SubscriberFilter::All, 1));
    for tag in 1..=2 {
        network.dispatch_to_subscribers(progress_message(
            peer.clone(),
            DeferredProgressMsg::BlockSync(tag),
        ));
    }
    assert_eq!(
        network.subscribers_to_peers_messages[0].progress_pending_len,
        2
    );

    drop(first_rx);
    let (replacement_tx, mut replacement_rx) = mpsc::channel(2);
    network.subscribe_to_peers_messages(Subscriber::new(replacement_tx, SubscriberFilter::All, 2));

    for tag in 1..=2 {
        assert_eq!(
            replacement_rx
                .try_recv()
                .expect("replacement receives exact retained suffix")
                .payload,
            DeferredProgressMsg::BlockSync(tag)
        );
    }
    assert!(matches!(
        replacement_rx.try_recv(),
        Err(TryRecvError::Empty)
    ));
    assert!(network.unrouted_reliable_deliveries.is_empty());
    assert_eq!(network.subscribers_to_peers_messages.len(), 1);
}

#[test]
fn dispatch_to_subscribers_keeps_subscriber_on_full_channel() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    let (tx, mut rx) = mpsc::channel(1);
    let peer = Peer::new(
        socket_addr!(127.0.0.1:2121),
        KeyPair::random().public_key().clone(),
    );
    let msg = PeerMessage::new(peer, DummyMsg, 1);
    tx.try_send(msg.try_clone_retained().expect("synthetic clone"))
        .expect("fill channel");
    network
        .subscribers_to_peers_messages
        .push(Subscriber::new(tx, SubscriberFilter::All, 1));

    network.dispatch_to_subscribers(msg);

    assert_eq!(
        network.subscribers_to_peers_messages.len(),
        1,
        "subscriber should be retained when queue is full"
    );
    let first = rx.try_recv().expect("expected buffered message");
    let PeerMessage {
        payload: DummyMsg, ..
    } = first;
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn progress_subscriber_full_retains_consensus_but_control_stays_lossy() {
    let Some(mut network) = bare_network_with::<RouteMsg>() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:2122),
        KeyPair::random().public_key().clone(),
    );
    network.current_topology.insert(peer.id().clone());
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(PeerMessage::new(peer.clone(), RouteMsg::Control, 1))
        .expect("prefill subscriber channel");
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 2));

    network.dispatch_to_subscribers(PeerMessage::new(peer.clone(), RouteMsg::Lane, 1));
    network.dispatch_to_subscribers(PeerMessage::new(peer.clone(), RouteMsg::Control, 1));
    assert_eq!(
        network.subscribers_to_peers_messages[0].progress_pending_len, 1,
        "only consensus progress may occupy the bounded progress backlog"
    );

    assert_eq!(
        rx.try_recv().expect("prefilled delivery").payload,
        RouteMsg::Control
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv().expect("retained consensus progress").payload,
        RouteMsg::Lane
    );
    assert_eq!(
        network.subscribers_to_peers_messages[0].progress_pending_len,
        0
    );
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn progress_subscriber_backlog_preserves_fifo_against_fresh_arrivals() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:2123),
        KeyPair::random().public_key().clone(),
    );
    network.current_topology.insert(peer.id().clone());
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(progress_message(
        peer.clone(),
        DeferredProgressMsg::BlockSync(0),
    ))
    .expect("prefill subscriber channel");
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 4));

    for tag in 1..=2 {
        network.dispatch_to_subscribers(progress_message(
            peer.clone(),
            DeferredProgressMsg::BlockSync(tag),
        ));
    }
    assert_eq!(
        network.subscribers_to_peers_messages[0].progress_pending_len,
        2
    );
    assert_eq!(
        rx.try_recv().expect("prefilled delivery").payload,
        DeferredProgressMsg::BlockSync(0)
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv().expect("oldest retained progress").payload,
        DeferredProgressMsg::BlockSync(1)
    );

    network.dispatch_to_subscribers(progress_message(peer, DeferredProgressMsg::BlockSync(3)));
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv().expect("second retained progress").payload,
        DeferredProgressMsg::BlockSync(2),
        "fresh progress must not barge ahead of the retained FIFO predecessor"
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv()
            .expect("fresh progress eventually follows")
            .payload,
        DeferredProgressMsg::BlockSync(3)
    );
}

#[test]
fn reliable_subscriber_backlog_survives_topology_rotation() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let old_validator = Peer::new(
        socket_addr!(127.0.0.1:2125),
        KeyPair::random().public_key().clone(),
    );
    network.current_topology.insert(old_validator.id().clone());
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(progress_message(
        old_validator.clone(),
        DeferredProgressMsg::BlockSync(0),
    ))
    .expect("prefill subscriber channel");
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 1));
    network.dispatch_to_subscribers(progress_message(
        old_validator,
        DeferredProgressMsg::Lane(7),
    ));

    network.current_topology.clear();
    network.flush_safety_subscribers();
    assert_eq!(
        network.subscribers_to_peers_messages[0].progress_pending_len, 1,
        "topology rotation must not orphan an already admitted reliable delivery"
    );
    assert_eq!(
        rx.try_recv().expect("prefilled item remains first").payload,
        DeferredProgressMsg::BlockSync(0)
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv()
            .expect("old-round progress survives the topology change")
            .payload,
        DeferredProgressMsg::Lane(7)
    );
}

#[test]
fn progress_subscriber_chunk_flood_preserves_lane_capacity_and_service() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:2124),
        KeyPair::random().public_key().clone(),
    );
    network.current_topology.insert(peer.id().clone());
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(progress_message(
        peer.clone(),
        DeferredProgressMsg::BlockSync(0),
    ))
    .expect("prefill subscriber channel");
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 64));

    for tag in 1..=64 {
        network.dispatch_to_subscribers(progress_message(
            peer.clone(),
            DeferredProgressMsg::Chunk(tag),
        ));
    }
    network.dispatch_to_subscribers(progress_message(peer, DeferredProgressMsg::Lane(99)));
    assert_eq!(
        network.subscribers_to_peers_messages[0].progress_pending_len, 65,
        "all byte-admitted bulk work and the independent lane witness must remain retained"
    );

    assert_eq!(
        rx.try_recv().expect("prefilled delivery").payload,
        DeferredProgressMsg::BlockSync(0)
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv()
            .expect("bulk queue gets its existing turn")
            .payload,
        DeferredProgressMsg::Chunk(1)
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv()
            .expect("lane queue receives the next fair turn")
            .payload,
        DeferredProgressMsg::Lane(99),
        "a chunk flood must not starve a consensus-lane progress witness"
    );
}

#[test]
fn byzantine_safety_flood_cannot_starve_another_peers_subscriber_message() {
    let Some(mut network) = bare_network_with::<SafetyMsg>() else {
        return;
    };
    let attacker = Peer::new(
        socket_addr!(127.0.0.1:2201),
        KeyPair::random().public_key().clone(),
    );
    let honest = Peer::new(
        socket_addr!(127.0.0.1:2202),
        KeyPair::random().public_key().clone(),
    );
    network.current_topology = HashSet::from([attacker.id().clone(), honest.id().clone()]);
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(PeerMessage::new(attacker.clone(), SafetyMsg(0), 1))
        .expect("prefill safety subscriber channel");
    network.subscribe_to_peers_messages(Subscriber::new(
        tx,
        SubscriberFilter::topics([message::Topic::ConsensusSafety]),
        2,
    ));

    let relayed_origin = Peer::new(
        socket_addr!(127.0.0.1:2203),
        KeyPair::random().public_key().clone(),
    );
    for tag in 1..=8 {
        network.dispatch_to_subscribers_from(
            PeerMessage::new(relayed_origin.clone(), SafetyMsg(tag), 1),
            attacker.id().clone(),
        );
    }
    network.dispatch_to_subscribers(PeerMessage::new(honest.clone(), SafetyMsg(99), 1));

    assert_eq!(
        rx.try_recv().expect("prefilled message").payload,
        SafetyMsg(0)
    );
    network.flush_safety_subscribers();
    assert_eq!(
        rx.try_recv()
            .expect("attacker's byte-bounded backlog turn")
            .payload,
        SafetyMsg(1)
    );
    network.flush_safety_subscribers();
    let delivered = rx.try_recv().expect("honest peer must retain its turn");
    assert_eq!(delivered.peer.id(), honest.id());
    assert_eq!(delivered.payload, SafetyMsg(99));
    assert_eq!(
        network.subscribers_to_peers_messages[0].safety_pending_len, 7,
        "the retained attacker suffix remains byte-owned after the honest source gets service"
    );
}

#[test]
fn dispatch_to_subscribers_tracks_unmatched_topics() {
    let Some(mut network) = bare_network_with::<TopicMsg>() else {
        return;
    };
    let (tx, mut rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(
        tx,
        SubscriberFilter::topics([message::Topic::TrustGossip]),
        1,
    ));
    let peer = Peer::new(
        socket_addr!(127.0.0.1:303),
        KeyPair::random().public_key().clone(),
    );

    let before = subscriber_unrouted_count();
    network.dispatch_to_subscribers(PeerMessage::new(peer, TopicMsg::Peer, 1));
    let after = subscriber_unrouted_count();

    assert!(
        after >= before + 1,
        "unmatched topics should increment the unrouted counter"
    );
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn subscriber_queue_full_counts_increment_by_topic() {
    let before_total = subscriber_queue_full_count();
    let before_safety = subscriber_queue_full_consensus_safety_count();
    let before_consensus = subscriber_queue_full_consensus_count();
    let before_chunks = subscriber_queue_full_consensus_chunk_count();
    inc_subscriber_queue_full_for_test(message::Topic::ConsensusSafety, 1);
    inc_subscriber_queue_full_for_test(message::Topic::Consensus, 2);
    inc_subscriber_queue_full_for_test(message::Topic::ConsensusChunk, 1);
    let after_total = subscriber_queue_full_count();
    let after_safety = subscriber_queue_full_consensus_safety_count();
    let after_consensus = subscriber_queue_full_consensus_count();
    let after_chunks = subscriber_queue_full_consensus_chunk_count();

    assert!(
        after_total >= before_total + 4,
        "queue-full counter should increase by at least the increment"
    );
    assert!(
        after_safety >= before_safety + 1,
        "safety drops must not be merged into ordinary consensus metrics"
    );
    assert!(
        after_consensus >= before_consensus + 2,
        "queue-full per-topic counter should track consensus drops"
    );
    assert!(
        after_chunks >= before_chunks + 1,
        "queue-full per-topic counter should track consensus chunk drops"
    );
}

#[test]
fn subscriber_unrouted_counts_increment_by_topic() {
    let before = subscriber_unrouted_count();
    let before_safety = subscriber_unrouted_consensus_safety_count();
    let before_peer = subscriber_unrouted_peer_gossip_count();
    let before_chunks = subscriber_unrouted_consensus_chunk_count();
    inc_subscriber_unrouted_for_test(message::Topic::ConsensusSafety, 1);
    inc_subscriber_unrouted_for_test(message::Topic::TrustGossip, 3);
    inc_subscriber_unrouted_for_test(message::Topic::ConsensusChunk, 1);
    let after = subscriber_unrouted_count();
    let after_safety = subscriber_unrouted_consensus_safety_count();
    let after_peer = subscriber_unrouted_peer_gossip_count();
    let after_chunks = subscriber_unrouted_consensus_chunk_count();

    assert!(
        after >= before + 5,
        "increment helper should increase subscriber unrouted count"
    );
    assert!(
        after_safety >= before_safety + 1,
        "unrouted safety traffic must have a distinct counter"
    );
    assert!(
        after_peer >= before_peer + 3,
        "trust-gossip should be grouped under peer gossip counters"
    );
    assert!(
        after_chunks >= before_chunks + 1,
        "consensus chunk drops should be tracked separately"
    );
}

#[test]
fn network_queue_depth_tracks_updates() {
    let _guard = queue_depth_test_guard();
    set_network_safety_queue_depth_for_test(0);
    set_network_queue_depth_for_test(true, 0);
    set_network_queue_depth_for_test(false, 0);
    set_network_safety_queue_depth_for_test(3);
    set_network_queue_depth_for_test(true, 12);
    set_network_queue_depth_for_test(false, 7);

    assert_eq!(network_queue_depth_safety(), 3);
    assert_eq!(network_queue_depth_high(), 12);
    assert_eq!(network_queue_depth_low(), 7);
}

#[test]
fn pending_connects_drop_outside_topology() {
    let mut network = match bare_network() {
        Some(net) => net,
        None => return,
    };

    let peer = Peer::new(
        socket_addr!(127.0.0.1:9),
        PeerId::from(KeyPair::random().public_key().clone()),
    );
    network
        .pending_connects
        .push((tokio::time::Instant::now(), peer));

    network.process_pending_connects();

    assert!(
        network.pending_connects.is_empty(),
        "pending connects for peers outside topology should be dropped"
    );
    assert!(
        network.connecting_peers.is_empty(),
        "connect should not be attempted for peers outside topology"
    );
}
