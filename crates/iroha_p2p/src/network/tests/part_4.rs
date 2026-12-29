#[test]
fn reliable_broadcast_snapshot_excludes_connected_observers() {
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let validator = PeerId::from(KeyPair::random().public_key().clone());
    let (observer, _observer_receivers) =
        progress_test_session(&mut network, socket_addr!(127.0.0.1:45703), 104, 2);
    network.current_topology.insert(validator.clone());

    assert_eq!(
        network.reliable_broadcast_targets(),
        Some(VecDeque::from([validator])),
        "an arbitrary authenticated observer is not part of the protocol fanout snapshot"
    );
    assert!(!network.current_topology.contains(&observer));
}

#[test]
fn flush_deferred_frames_sends_unbound_entries_to_current_session() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, mut receivers) =
        dummy_test_session(&mut network, socket_addr!(127.0.0.1:45682), 7, 4);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::High,
        None,
        tokio::time::Instant::now(),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    ));
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "successful flush should remove the peer queue"
    );
    let received = receivers
        .try_recv_high_control()
        .expect("unbound frame should be sent to the current peer session");
    assert_eq!(received.origin, network.self_id);
    match received.target {
        RelayTarget::Direct(target) => assert_eq!(target, peer_id),
        RelayTarget::Broadcast => panic!("expected direct relay target"),
    }
}

#[test]
fn flush_deferred_frames_drops_stale_connection_binding_without_posting() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, mut receivers) =
        dummy_test_session(&mut network, socket_addr!(127.0.0.1:45683), 8, 4);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::High,
        Some(7),
        tokio::time::Instant::now(),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    ));
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "stale entries should be dropped instead of restored"
    );
}

#[test]
fn flush_deferred_frames_rebinds_reliable_stale_connection() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };
    let (peer_id, mut receivers) =
        progress_test_session(&mut network, socket_addr!(127.0.0.1:45685), 8, 2);
    assert!(
        network
            .deferred_send_queue
            .enqueue(
                peer_id.clone(),
                RelayMessage::new(
                    network.self_id.clone(),
                    RelayTarget::Direct(peer_id.clone()),
                    DEFAULT_RELAY_TTL,
                    Priority::High,
                    DeferredProgressMsg::Lane(7),
                ),
                message::Topic::Consensus,
                Some(7),
                tokio::time::Instant::now(),
            )
            .enqueued
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    ));
    assert_eq!(
        receivers
            .try_recv_any()
            .expect("reliable frame bound to the old connection must reach the replacement")
            .payload,
        DeferredProgressMsg::Lane(7)
    );
}

#[test]
fn flush_deferred_frames_restores_remaining_entries_on_backpressure() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, _receivers) =
        full_dummy_test_session(&mut network, socket_addr!(127.0.0.1:45684), 9);

    let now = tokio::time::Instant::now();
    let _ = defer_other(&mut network, &peer_id, Priority::High, None, now);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::High,
        None,
        now + Duration::from_millis(1),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Backpressured(9)
    ));
    let entries = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("backpressure should keep deferred entries for retry");
    let priorities: Vec<Priority> = entries.iter().map(|entry| entry.frame.priority).collect();
    let connection_bindings: Vec<Option<ConnectionId>> = entries
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    assert_eq!(priorities, vec![Priority::High, Priority::High]);
    assert_eq!(connection_bindings, vec![None, None]);
}

#[test]
fn full_safety_lane_cannot_block_deferred_block_sync_progress() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<DeferredProgressMsg>() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45695);
    let (handle, mut receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DeferredProgressMsg>>(1);
    handle
        .post(relay_frame(
            network.self_id.clone(),
            &peer_id,
            Priority::High,
            DeferredProgressMsg::Safety(0),
        ))
        .expect("test safety lane prefill should succeed");
    insert_ref_peer(&mut network, peer_id.clone(), peer_addr, 10, handle, true);

    let now = tokio::time::Instant::now();
    assert!(
        network
            .deferred_send_queue
            .enqueue(
                peer_id.clone(),
                relay_frame(
                    network.self_id.clone(),
                    &peer_id,
                    Priority::High,
                    DeferredProgressMsg::Safety(1),
                ),
                message::Topic::ConsensusSafety,
                None,
                now,
            )
            .enqueued
    );
    assert!(
        network
            .deferred_send_queue
            .enqueue(
                peer_id.clone(),
                relay_frame(
                    network.self_id.clone(),
                    &peer_id,
                    Priority::High,
                    DeferredProgressMsg::BlockSync(2),
                ),
                message::Topic::BlockSync,
                None,
                now + Duration::from_millis(1),
            )
            .enqueued
    );

    assert_eq!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Backpressured(10)
    );
    assert!(matches!(
        receivers.try_recv_high_control(),
        Ok(RelayMessage {
            payload: DeferredProgressMsg::BlockSync(2),
            ..
        })
    ));
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "the successfully posted progress witness must leave the deferred queue"
    );
    assert_eq!(
        network
            .deferred_send_queue
            .safety_by_peer
            .get(&peer_id)
            .map(VecDeque::len),
        Some(1),
        "the blocked safety frame must retain exact ownership"
    );

    assert!(matches!(
        receivers.try_recv_consensus_safety(),
        Ok(RelayMessage {
            payload: DeferredProgressMsg::Safety(0),
            ..
        })
    ));
    assert_eq!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    );
    assert!(matches!(
        receivers.try_recv_consensus_safety(),
        Ok(RelayMessage {
            payload: DeferredProgressMsg::Safety(1),
            ..
        })
    ));
}

#[test]
fn live_session_backpressure_defers_retry_with_current_connection() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, _receivers) =
        full_dummy_test_session(&mut network, socket_addr!(127.0.0.1:45685), 55);

    assert!(
        network.send_frame_to_peer(
            &peer_id,
            dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
            message::Topic::Other,
        ),
        "full live peer queue should defer the retry"
    );

    let connection_binding = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .and_then(|entries| entries.back())
        .map(|entry| entry.bound_connection_id);
    assert_eq!(
        connection_binding,
        Some(Some(55)),
        "live-session retry must remain tied to the connection that backpressured"
    );
}

#[test]
fn deferred_retry_tick_resumes_after_capacity_opens_without_a_new_send() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, mut receivers) =
        full_dummy_test_session(&mut network, socket_addr!(127.0.0.1:45696), 56);

    assert!(network.send_frame_to_peer(
        &peer_id,
        dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
        message::Topic::Other,
    ));
    assert!(network.deferred_send_queue.retry_members.contains(&peer_id));
    let _prefill = receivers
        .try_recv_high_control()
        .expect("draining the peer lane should open capacity");

    network.retry_deferred_frames();

    assert!(
        receivers.try_recv_high_control().is_ok(),
        "the retry clock must deliver retained work without another outbound post"
    );
    assert!(!network.deferred_send_queue.by_peer.contains_key(&peer_id));
    assert!(!network.deferred_send_queue.retry_members.contains(&peer_id));
}

#[test]
fn flush_deferred_frames_expires_entries_before_posting() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    network.deferred_send_queue = DeferredPeerFrameQueue::new(4, usize::MAX, Duration::ZERO);
    let (peer_id, mut receivers) =
        dummy_test_session(&mut network, socket_addr!(127.0.0.1:45689), 91, 4);
    let dropped_before = deferred_send_dropped_count();
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::High,
        None,
        tokio::time::Instant::now(),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    ));
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "expired deferred entries should be removed during flush"
    );
    assert!(
        deferred_send_dropped_count() >= dropped_before.saturating_add(1),
        "expired flush should increment the deferred-drop counter"
    );
}

#[test]
fn send_frame_to_peer_flushes_queued_frame_before_current_frame() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, mut receivers) =
        dummy_test_session(&mut network, socket_addr!(127.0.0.1:45690), 92, 4);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::Low,
        None,
        tokio::time::Instant::now(),
    );

    assert!(
        network.send_frame_to_peer(
            &peer_id,
            dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
            message::Topic::Other,
        ),
        "current frame should be posted after queued frames flush"
    );
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "successful send should leave no deferred queue"
    );
    let first = receivers
        .try_recv_other()
        .expect("queued frame should be posted first");
    let second = receivers
        .try_recv_high_control()
        .expect("current frame should be posted after queued frame");
    assert!(matches!(first.priority, Priority::Low));
    assert!(matches!(second.priority, Priority::High));
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
}

#[test]
fn send_frame_to_peer_defers_current_frame_when_deferred_flush_backpressures() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let (peer_id, _receivers) =
        full_dummy_test_session(&mut network, socket_addr!(127.0.0.1:45691), 93);

    let now = tokio::time::Instant::now();
    let _ = defer_other(&mut network, &peer_id, Priority::Low, None, now);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::Low,
        None,
        now + Duration::from_millis(1),
    );

    assert!(
        network.send_frame_to_peer(
            &peer_id,
            dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
            message::Topic::Other,
        ),
        "current frame should be deferred when deferred flush hits backpressure"
    );
    let entries = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("backpressure should keep deferred entries for retry");
    let connection_bindings: Vec<Option<ConnectionId>> = entries
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    let priorities: Vec<Priority> = entries.iter().map(|entry| entry.frame.priority).collect();
    assert_eq!(connection_bindings, vec![None, Some(93)]);
    assert_eq!(priorities, vec![Priority::Low, Priority::High]);
}

#[test]
fn send_frame_to_peer_defers_current_frame_after_deferred_flush_closes_session() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_addr = socket_addr!(127.0.0.1:45692);
    let peer_id = closed_dummy_test_session(&mut network, peer_addr.clone(), 94, 4);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (
                tokio::time::Instant::now() + Duration::from_secs(1),
                Duration::from_millis(25),
            ),
        )]),
    );
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::Low,
        Some(94),
        tokio::time::Instant::now(),
    );

    assert!(
        network.send_frame_to_peer(
            &peer_id,
            dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
            message::Topic::Other,
        ),
        "current frame should be deferred after flush removes a closed session"
    );
    assert!(
        !network.peers.contains_key(&peer_id),
        "closed deferred flush should remove the peer"
    );
    let entries = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("both unsent frames should be queued for the next session");
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .all(|entry| entry.bound_connection_id.is_none())
    );
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.frame.priority)
            .collect::<Vec<_>>(),
        vec![Priority::Low, Priority::High]
    );
    assert!(
        !network.pending_connects.is_empty(),
        "closed-session flush should schedule reconnect work"
    );
}

#[test]
fn flush_deferred_frames_restores_all_entries_when_peer_missing() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let now = tokio::time::Instant::now();
    let _ = defer_other(&mut network, &peer_id, Priority::Low, None, now);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::High,
        Some(77),
        now + Duration::from_millis(1),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::PeerMissing
    ));
    let connection_bindings: Vec<Option<ConnectionId>> = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("peer-missing flush should restore queued frames")
        .iter()
        .map(|entry| entry.bound_connection_id)
        .collect();
    assert_eq!(
        connection_bindings,
        vec![None, Some(77)],
        "unposted frames should stay queued in their original order"
    );
}

#[test]
fn flush_deferred_frames_closed_session_restores_remaining_unbound() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_id = closed_dummy_test_session(&mut network, socket_addr!(127.0.0.1:45686), 88, 4);
    network.incoming_active.insert(88);
    network
        .last_active
        .insert(peer_id.clone(), tokio::time::Instant::now());

    let now = tokio::time::Instant::now();
    let _ = defer_other(&mut network, &peer_id, Priority::Low, Some(88), now);
    let _ = defer_other(
        &mut network,
        &peer_id,
        Priority::High,
        Some(88),
        now + Duration::from_millis(1),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::PeerMissing
    ));
    assert!(
        !network.peers.contains_key(&peer_id),
        "closed peer handle should remove the peer"
    );
    assert!(
        !network.incoming_active.contains(&88),
        "closed peer handle should clear incoming activity"
    );
    assert!(
        !network.last_active.contains_key(&peer_id),
        "closed peer handle should clear last-active state"
    );
    let entries = network
        .deferred_send_queue
        .by_peer
        .get(&peer_id)
        .expect("all unsent deferred frames should be restored for a future session");
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .all(|entry| entry.bound_connection_id.is_none()),
        "all unsent entries must be unbound after the old session is removed"
    );
}

#[test]
fn live_session_closed_defers_retry_unbound_and_removes_peer() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_addr = socket_addr!(127.0.0.1:45687);
    let peer_id = closed_dummy_test_session(&mut network, peer_addr.clone(), 89, 4);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (
                tokio::time::Instant::now() + Duration::from_secs(1),
                Duration::from_millis(25),
            ),
        )]),
    );

    assert!(
        network.send_frame_to_peer(
            &peer_id,
            dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
            message::Topic::Other,
        ),
        "closed live peer should defer the retry for a future session"
    );
    assert!(
        !network.peers.contains_key(&peer_id),
        "closed peer handle should remove the live peer"
    );
    assert_eq!(
        network
            .deferred_send_queue
            .by_peer
            .get(&peer_id)
            .and_then(|entries| entries.front())
            .map(|entry| entry.bound_connection_id),
        Some(None),
        "retry should not be tied to the closed transport tenure"
    );
    assert!(
        !network.pending_connects.is_empty(),
        "closed live peer should schedule reconnect work when it remains in topology"
    );
}

#[test]
fn flush_deferred_frames_skips_trust_gossip_when_peer_capability_disabled() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<TopicMsg>() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45688);
    let (handle, receivers) = crate::peer::handles::test_peer_handle::<WireMessage<TopicMsg>>(4);
    drop(receivers);
    insert_ref_peer(&mut network, peer_id.clone(), peer_addr, 90, handle, false);
    let skipped_before = trust_gossip_skipped_capability_off_count();
    let _ = network.deferred_send_queue.enqueue(
        peer_id.clone(),
        relay_frame(
            network.self_id.clone(),
            &peer_id,
            Priority::Low,
            TopicMsg::Trust,
        ),
        message::Topic::TrustGossip,
        None,
        tokio::time::Instant::now(),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    ));
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "capability-skipped frames should not be restored"
    );
    assert!(
        network.peers.contains_key(&peer_id),
        "capability skip should not drop an otherwise live peer"
    );
    assert!(
        trust_gossip_skipped_capability_off_count() >= skipped_before.saturating_add(1),
        "capability skip metric should increment"
    );
}

#[test]
fn flush_deferred_frames_skips_trust_gossip_when_local_capability_disabled() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<TopicMsg>() else {
        return;
    };

    network.trust_gossip = false;
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45693);
    let (handle, mut receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<TopicMsg>>(4);
    insert_ref_peer(&mut network, peer_id.clone(), peer_addr, 95, handle, true);
    let skipped_before = trust_gossip_skipped_capability_off_count();
    let _ = network.deferred_send_queue.enqueue(
        peer_id.clone(),
        relay_frame(
            network.self_id.clone(),
            &peer_id,
            Priority::Low,
            TopicMsg::Trust,
        ),
        message::Topic::TrustGossip,
        None,
        tokio::time::Instant::now(),
    );

    assert!(matches!(
        network.flush_deferred_frames_for_peer(&peer_id),
        DeferredFlushOutcome::Flushed
    ));
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "locally skipped trust-gossip frames should not be restored"
    );
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
    assert!(
        trust_gossip_skipped_capability_off_count() >= skipped_before.saturating_add(1),
        "local capability skip metric should increment"
    );
}

#[test]
fn live_session_skips_trust_gossip_when_peer_capability_disabled() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network_with::<TopicMsg>() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45694);
    let (handle, mut receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<TopicMsg>>(4);
    insert_ref_peer(&mut network, peer_id.clone(), peer_addr, 96, handle, false);
    let skipped_before = trust_gossip_skipped_capability_off_count();

    assert!(
        !network.send_frame_to_peer(
            &peer_id,
            relay_frame(
                network.self_id.clone(),
                &peer_id,
                Priority::High,
                TopicMsg::Trust,
            ),
            message::Topic::TrustGossip,
        ),
        "live trust-gossip send should be skipped when peer lacks capability"
    );
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&peer_id),
        "capability skip should not defer the live frame"
    );
    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
    assert!(
        network.peers.contains_key(&peer_id),
        "capability skip should keep the live peer"
    );
    assert!(
        trust_gossip_skipped_capability_off_count() >= skipped_before.saturating_add(1),
        "live capability skip metric should increment"
    );
}

#[test]
fn live_session_post_overflow_disconnect_policy_defers_unbound() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    network.disconnect_on_post_overflow = true;
    let peer_addr = socket_addr!(127.0.0.1:45695);
    let (peer_id, _receivers) = full_dummy_test_session(&mut network, peer_addr.clone(), 97);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (
                tokio::time::Instant::now() + Duration::from_secs(1),
                Duration::from_millis(25),
            ),
        )]),
    );
    let overflows_before = post_overflow_count();

    assert!(
        network.send_frame_to_peer(
            &peer_id,
            dummy_relay_frame(network.self_id.clone(), &peer_id, Priority::High),
            message::Topic::Other,
        ),
        "overflow disconnect policy should defer the retry for a future session"
    );
    assert!(
        !network.peers.contains_key(&peer_id),
        "overflow disconnect policy should remove the peer"
    );
    assert_eq!(
        network
            .deferred_send_queue
            .by_peer
            .get(&peer_id)
            .and_then(|entries| entries.front())
            .map(|entry| entry.bound_connection_id),
        Some(None),
        "retry after overflow disconnect should not keep the old connection binding"
    );
    assert!(
        !network.pending_connects.is_empty(),
        "overflow disconnect should schedule reconnect work"
    );
    assert!(
        post_overflow_count() >= overflows_before.saturating_add(1),
        "overflow counter should increment"
    );
}

#[test]
fn send_frame_to_self_is_not_deferred() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let self_id = network.self_id.clone();
    assert!(
        !network.send_frame_to_peer(
            &self_id,
            dummy_relay_frame(network.self_id.clone(), &self_id, Priority::Low),
            message::Topic::Other,
        ),
        "self-directed direct frames should not be sent"
    );
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&self_id),
        "self-directed direct frames should not be deferred"
    );
}

#[test]
fn post_routes_unconnected_target_through_live_hub() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;
    let hub_id = PeerId::from(KeyPair::random().public_key().clone());
    let hub_addr = socket_addr!(127.0.0.1:45696);
    let target_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut hub_receivers =
        dummy_test_session_for(&mut network, hub_id.clone(), hub_addr.clone(), 98, 4);
    network.relay_hub_addresses.push(hub_addr.clone());
    network
        .current_peers_addresses
        .push((hub_id.clone(), hub_addr));
    network.relay_trusted_peers.insert(hub_id.clone());
    network.current_topology.insert(hub_id.clone());
    network
        .peers
        .get_mut(&hub_id)
        .expect("connected relay hub")
        .relay_role = RelayRole::Hub;
    network.relay_hub_peer = Some(hub_id);

    network.post(Post {
        data: DummyMsg,
        peer_id: target_id.clone(),
        priority: Priority::High,
    });

    let received = hub_receivers
        .try_recv_high_control()
        .expect("unconnected target should be routed through the hub");
    assert_eq!(received.origin, network.self_id);
    assert!(matches!(received.priority, Priority::High));
    match received.target {
        RelayTarget::Direct(target) => assert_eq!(target, target_id),
        RelayTarget::Broadcast => panic!("expected direct relay target"),
    }
    assert!(
        !network.deferred_send_queue.by_peer.contains_key(&target_id),
        "hub-routed post should not also defer against the unconnected target"
    );
}

#[test]
fn post_prefers_connected_target_over_hub_route() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;
    let hub_id = PeerId::from(KeyPair::random().public_key().clone());
    let hub_addr = socket_addr!(127.0.0.1:45697);
    let target_id = PeerId::from(KeyPair::random().public_key().clone());
    let target_addr = socket_addr!(127.0.0.1:45698);
    let mut hub_receivers =
        dummy_test_session_for(&mut network, hub_id.clone(), hub_addr.clone(), 99, 4);
    let mut target_receivers =
        dummy_test_session_for(&mut network, target_id.clone(), target_addr, 100, 4);
    network.relay_hub_addresses.push(hub_addr.clone());
    network
        .current_peers_addresses
        .push((hub_id.clone(), hub_addr));
    network.current_topology.insert(hub_id);

    network.post(Post {
        data: DummyMsg,
        peer_id: target_id.clone(),
        priority: Priority::Low,
    });

    let received = target_receivers
        .try_recv_other()
        .expect("connected target should receive the direct post");
    match received.target {
        RelayTarget::Direct(target) => assert_eq!(target, target_id),
        RelayTarget::Broadcast => panic!("expected direct relay target"),
    }
    assert!(matches!(
        hub_receivers.try_recv_other(),
        Err(TryRecvError::Empty)
    ));
}

#[test]
fn broadcast_sends_broadcast_frame_to_all_connected_peers() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_one = PeerId::from(KeyPair::random().public_key().clone());
    let peer_two = PeerId::from(KeyPair::random().public_key().clone());
    let mut receivers_one = dummy_test_session_for(
        &mut network,
        peer_one,
        socket_addr!(127.0.0.1:45699),
        101,
        4,
    );
    let mut receivers_two = dummy_test_session_for(
        &mut network,
        peer_two,
        socket_addr!(127.0.0.1:45700),
        102,
        4,
    );

    network.broadcast(Broadcast {
        data: DummyMsg,
        priority: Priority::High,
    });

    for received in [
        receivers_one
            .try_recv_high_control()
            .expect("first peer should receive broadcast"),
        receivers_two
            .try_recv_high_control()
            .expect("second peer should receive broadcast"),
    ] {
        assert_eq!(received.origin, network.self_id);
        assert!(matches!(received.priority, Priority::High));
        assert!(matches!(received.target, RelayTarget::Broadcast));
    }
}

#[test]
fn forward_broadcast_skips_incoming_peer_and_forwards_to_others() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let incoming_peer = Peer::new(
        socket_addr!(127.0.0.1:45701),
        KeyPair::random().public_key().clone(),
    );
    let other_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut incoming_receivers = dummy_peer_session(&mut network, &incoming_peer, 103, 4);
    let mut other_receivers = dummy_test_session_for(
        &mut network,
        other_id,
        socket_addr!(127.0.0.1:45702),
        104,
        4,
    );
    let origin_key_pair = KeyPair::random();
    let origin = PeerId::from(origin_key_pair.public_key().clone());
    let relay = RelayMessage::new_signed(
        &origin_key_pair,
        RelayTarget::Broadcast,
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    );

    network.forward_broadcast(
        &incoming_peer,
        &relay,
        DEFAULT_RELAY_TTL - 1,
        message::Topic::Other,
    );

    assert!(matches!(
        incoming_receivers.try_recv_other(),
        Err(TryRecvError::Empty)
    ));
    let received = other_receivers
        .try_recv_other()
        .expect("broadcast should be forwarded to peers other than the sender");
    assert_eq!(received.origin, origin);
    assert!(matches!(received.target, RelayTarget::Broadcast));
    assert_eq!(received.ttl, DEFAULT_RELAY_TTL - 1);
    received
        .verify_origin_signature()
        .expect("TTL-only forwarding must preserve the origin signature");
}

#[test]
fn forward_direct_drops_frame_targeted_at_sender() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let incoming_peer = Peer::new(
        socket_addr!(127.0.0.1:45703),
        KeyPair::random().public_key().clone(),
    );
    let mut receivers = dummy_peer_session(&mut network, &incoming_peer, 105, 4);
    let origin_key_pair = KeyPair::random();
    let relay = RelayMessage::new_signed(
        &origin_key_pair,
        RelayTarget::Direct(incoming_peer.id().clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        DummyMsg,
    );

    network.forward_direct(
        &incoming_peer,
        &relay,
        incoming_peer.id(),
        DEFAULT_RELAY_TTL - 1,
        message::Topic::Other,
    );

    assert!(matches!(receivers.try_recv_any(), Err(TryRecvError::Empty)));
}

#[test]
fn relay_hub_selection_requires_trusted_peer_when_allowlist_present() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;

    let hub_addr = socket_addr!(127.0.0.1:45704);
    let hub_id = PeerId::from(KeyPair::random().public_key().clone());
    let trusted_other = PeerId::from(KeyPair::random().public_key().clone());
    let target = PeerId::from(KeyPair::random().public_key().clone());
    network.relay_hub_addresses.push(hub_addr.clone());
    network
        .current_peers_addresses
        .push((hub_id.clone(), hub_addr));
    network.current_topology.insert(hub_id);
    network.relay_trusted_peers.insert(trusted_other);

    assert_eq!(
        network.relay_route_for_unconnected_post_target(&target),
        None,
        "configured hubs outside the trusted relay set should not be selected"
    );
    assert!(
        network.relay_hub_peer.is_none(),
        "untrusted configured hub should leave no selected relay hub"
    );
}

#[test]
fn relay_hub_selection_clears_when_mode_disabled() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;

    let hub_addr = socket_addr!(127.0.0.1:45705);
    let hub_id = PeerId::from(KeyPair::random().public_key().clone());
    network.relay_hub_addresses.push(hub_addr.clone());
    network.relay_trusted_peers.insert(hub_id.clone());
    let _receivers = dummy_test_session_for(&mut network, hub_id.clone(), hub_addr, 45705, 1);
    network
        .peers
        .get_mut(&hub_id)
        .expect("authenticated hub peer")
        .relay_role = RelayRole::Hub;
    network.relay_hub_peer = Some(hub_id.clone());

    assert_eq!(network.ensure_hub_peer(), Some(hub_id));
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Disabled;

    assert_eq!(network.ensure_hub_peer(), None);
    assert!(
        network.relay_hub_peer.is_none(),
        "relay hub selection should be cleared outside relay modes"
    );
}

#[test]
fn spoke_startup_dials_only_trusted_hub_and_selects_after_authenticated_hub_role() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;
    replace_test_authenticated_source_geometry(&mut network, 1, Some(HashSet::new()));

    let hub = Peer::new(
        socket_addr!(127.0.0.1:45707),
        KeyPair::random().public_key().clone(),
    );
    let arbitrary = Peer::new(
        socket_addr!(127.0.0.1:45708),
        KeyPair::random().public_key().clone(),
    );
    network.relay_hub_addresses.push(hub.address().clone());

    network.set_current_peers_addresses(UpdatePeers(vec![
        (hub.id().clone(), hub.address().clone()),
        (arbitrary.id().clone(), arbitrary.address().clone()),
    ]));

    assert!(network.relay_hub_peer.is_none());
    assert!(network.current_topology.is_empty());
    assert!(
        network
            .pending_connects
            .iter()
            .any(|(_, candidate)| candidate == &hub),
        "address resolution should schedule the configured trusted hub"
    );
    assert!(
        network
            .pending_connects
            .iter()
            .all(|(_, candidate)| candidate.id() != arbitrary.id()),
        "spoke startup must not dial an arbitrary resolved peer"
    );
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::new())
    );

    let arbitrary_conn_id = 45_708;
    network.incoming_pending.insert(arbitrary_conn_id);
    let (arbitrary_receivers, mut arbitrary_receiver) = connect_dummy_peer(
        &mut network,
        &arbitrary,
        arbitrary_conn_id,
        0,
        RelayRole::Hub,
    );
    assert!(arbitrary_receivers.termination_requested());
    assert!(matches!(
        arbitrary_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    assert!(!network.peers.contains_key(arbitrary.id()));
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::new())
    );

    let wrong_role_conn_id = 45_709;
    network.incoming_pending.insert(wrong_role_conn_id);
    let (wrong_role_receivers, mut wrong_role_receiver) =
        connect_dummy_peer(&mut network, &hub, wrong_role_conn_id, 0, RelayRole::Spoke);
    assert!(wrong_role_receivers.termination_requested());
    assert!(matches!(
        wrong_role_receiver.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    assert!(network.relay_hub_peer.is_none());

    let hub_conn_id = 45_710;
    network.incoming_pending.insert(hub_conn_id);
    let (hub_receivers, mut hub_receiver) =
        connect_dummy_peer(&mut network, &hub, hub_conn_id, 1, RelayRole::Hub);

    assert!(hub_receiver.try_recv().is_ok());
    assert!(!hub_receivers.termination_requested());
    assert_eq!(network.relay_hub_peer, Some(hub.id().clone()));
    assert_eq!(network.current_topology, HashSet::from([hub.id().clone()]));
    assert_eq!(
        network.inbound_frame_byte_budgets.protected_sources(),
        Some(HashSet::from([hub.id().clone()]))
    );
}

#[test]
fn configured_hub_detection_prefers_trusted_peer_allowlist() {
    let Some(mut network) = bare_network() else {
        return;
    };

    let trusted_peer = Peer::new(
        socket_addr!(127.0.0.1:45706),
        KeyPair::random().public_key().clone(),
    );
    let untrusted_peer = Peer::new(
        socket_addr!(127.0.0.1:45706),
        KeyPair::random().public_key().clone(),
    );
    network
        .relay_trusted_peers
        .insert(trusted_peer.id().clone());

    assert!(network.is_configured_hub_peer(&trusted_peer, RelayRole::Hub));
    assert!(
        !network.is_configured_hub_peer(&untrusted_peer, RelayRole::Hub),
        "trusted relay allowlist should override address-only hub matching"
    );
    assert!(
        !network.is_configured_hub_peer(&trusted_peer, RelayRole::Spoke),
        "non-hub relay roles should not be treated as configured hubs"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_message_hub_forwards_direct_frame_with_decremented_ttl() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    network.relay_role = RelayRole::Hub;

    let incoming_key_pair = KeyPair::random();
    let incoming_peer = Peer::new(
        socket_addr!(127.0.0.1:45707),
        incoming_key_pair.public_key().clone(),
    );
    let target_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut target_receivers = dummy_test_session_for(
        &mut network,
        target_id.clone(),
        socket_addr!(127.0.0.1:45708),
        106,
        4,
    );

    network
        .peer_message(PeerMessage::new(
            incoming_peer.clone(),
            RelayMessage::new_signed(
                &incoming_key_pair,
                RelayTarget::Direct(target_id.clone()),
                3,
                Priority::High,
                DummyMsg,
            ),
            1,
        ))
        .await;

    let forwarded = target_receivers
        .try_recv_high_control()
        .expect("hub should forward direct relay frame to target");
    assert_eq!(forwarded.origin, *incoming_peer.id());
    assert_eq!(forwarded.ttl, 2);
    assert!(matches!(forwarded.priority, Priority::High));
    match forwarded.target {
        RelayTarget::Direct(target) => assert_eq!(target, target_id),
        RelayTarget::Broadcast => panic!("expected direct relay target"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_message_hub_drops_expired_direct_frame_for_remote_target() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    network.relay_role = RelayRole::Hub;

    let incoming_key_pair = KeyPair::random();
    let incoming_peer = Peer::new(
        socket_addr!(127.0.0.1:45709),
        incoming_key_pair.public_key().clone(),
    );
    let target_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut target_receivers = dummy_test_session_for(
        &mut network,
        target_id.clone(),
        socket_addr!(127.0.0.1:45710),
        107,
        4,
    );

    network
        .peer_message(PeerMessage::new(
            incoming_peer.clone(),
            RelayMessage::new_signed(
                &incoming_key_pair,
                RelayTarget::Direct(target_id),
                0,
                Priority::Low,
                DummyMsg,
            ),
            1,
        ))
        .await;

    assert!(matches!(
        target_receivers.try_recv_other(),
        Err(TryRecvError::Empty)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_message_hub_broadcast_forwards_and_delivers_locally() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    network.relay_role = RelayRole::Hub;

    let incoming_key_pair = KeyPair::random();
    let incoming_peer = Peer::new(
        socket_addr!(127.0.0.1:45711),
        incoming_key_pair.public_key().clone(),
    );
    let other_id = PeerId::from(KeyPair::random().public_key().clone());
    let mut other_receivers = dummy_test_session_for(
        &mut network,
        other_id,
        socket_addr!(127.0.0.1:45712),
        108,
        4,
    );
    let (subscriber_tx, mut subscriber_rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(subscriber_tx, SubscriberFilter::All, 1));

    network
        .peer_message(PeerMessage::new(
            incoming_peer.clone(),
            RelayMessage::new_signed(
                &incoming_key_pair,
                RelayTarget::Broadcast,
                2,
                Priority::Low,
                DummyMsg,
            ),
            1,
        ))
        .await;

    let forwarded = other_receivers
        .try_recv_other()
        .expect("hub should forward broadcast relay frame");
    assert_eq!(forwarded.origin, *incoming_peer.id());
    assert_eq!(forwarded.ttl, 1);
    assert!(matches!(forwarded.target, RelayTarget::Broadcast));

    let delivered = subscriber_rx
        .try_recv()
        .expect("hub should deliver broadcast locally");
    assert_eq!(delivered.peer.id(), incoming_peer.id());
}

#[test]
fn missing_session_consensus_burst_is_bounded_and_coalesces_reconnect() {
    let _guard = deferred_send_test_guard();
    let Some(mut network) = bare_network() else {
        return;
    };

    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_addr = socket_addr!(127.0.0.1:45680);
    network.current_topology.insert(peer_id.clone());
    network
        .current_peers_addresses
        .push((peer_id.clone(), peer_addr.clone()));

    let now = tokio::time::Instant::now();
    network.retry_backoff.insert(
        peer_id.clone(),
        HashMap::from([(
            peer_addr.to_string(),
            (now + Duration::from_secs(2), Duration::from_millis(50)),
        )]),
    );

    let reconnect_before = session_reconnect_total();
    let capacity = network.deferred_send_queue.max_per_peer;
    let lane_capacity = network.deferred_send_queue.progress_count_capacity(
        &peer_id,
        message::Topic::Consensus,
        message::SubscriberRoute::General,
    );
    assert_eq!(
        lane_capacity,
        capacity
            .checked_sub(2)
            .expect("deferred geometry reserves safety and bulk slots"),
        "a lane flood must leave one exact service rank for safety and bulk progress"
    );
    let attempts = capacity.saturating_add(8);
    let mut accepted = 0usize;
    let mut rejected = 0usize;
    for _ in 0..attempts {
        let frame = RelayMessage::new(
            network.self_id.clone(),
            RelayTarget::Direct(peer_id.clone()),
            DEFAULT_RELAY_TTL,
            Priority::High,
            DummyMsg,
        );
        if network.send_frame_to_peer(&peer_id, frame, message::Topic::Consensus) {
            accepted = accepted.saturating_add(1);
        } else {
            rejected = rejected.saturating_add(1);
        }
    }

    assert_eq!(
        accepted, lane_capacity,
        "bounded lane admission must stop at its exact class-isolated capacity"
    );
    assert_eq!(
        rejected,
        attempts.saturating_sub(lane_capacity),
        "every lane attempt beyond its reserved share must report failure"
    );
    {
        let entries =
            network.deferred_send_queue.by_peer.get(&peer_id).expect(
                "accepted progress frames should remain source-owned by the deferred queue",
            );
        assert_eq!(entries.len(), lane_capacity);
        assert!(
            entries
                .iter()
                .all(|entry| entry.bound_connection_id.is_none())
        );
    }

    for topic in [message::Topic::BlockSync, message::Topic::ConsensusSafety] {
        let frame = RelayMessage::new(
            network.self_id.clone(),
            RelayTarget::Direct(peer_id.clone()),
            DEFAULT_RELAY_TTL,
            Priority::High,
            DummyMsg,
        );
        assert!(
            network.send_frame_to_peer(&peer_id, frame, topic),
            "the count ranks reserved from the lane flood must admit {topic:?}"
        );
    }
    let (retained, _, safety_retained, _) = network
        .deferred_send_queue
        .peer_retained(&peer_id)
        .expect("class-isolated progress entries remain accounted");
    assert_eq!(retained, capacity);
    assert_eq!(safety_retained, 1);
    assert_eq!(
        network.deferred_send_queue.by_peer[&peer_id].len(),
        capacity.saturating_sub(1)
    );
    assert!(
        network.deferred_send_queue.by_peer[&peer_id]
            .iter()
            .chain(network.deferred_send_queue.safety_by_peer[&peer_id].iter())
            .all(|entry| entry.bound_connection_id.is_none())
    );

    let overflow = RelayMessage::new(
        network.self_id.clone(),
        RelayTarget::Direct(peer_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::High,
        DummyMsg,
    );
    assert!(
        !network.send_frame_to_peer(&peer_id, overflow, message::Topic::Consensus),
        "no progress class may exceed the full aggregate count owner"
    );
    assert_eq!(
        network
            .deferred_send_queue
            .peer_retained(&peer_id)
            .map(|(retained, _, _, _)| retained),
        Some(capacity),
        "overflow must preserve every previously admitted progress witness"
    );
    assert!(
        network.pending_connects.len() <= 1,
        "consensus burst should not schedule duplicate reconnect attempts"
    );
    assert!(
        network
            .connecting_peers
            .values()
            .filter(|peer| peer.id() == &peer_id)
            .count()
            <= 1,
        "consensus burst should not spawn duplicate active reconnects"
    );
    assert_eq!(
        session_reconnect_total(),
        reconnect_before.saturating_add(1),
        "consensus burst should trigger one reconnect per unsatisfied peer session"
    );
}

#[test]
fn allowlist_only_does_not_gate_ip_without_cidr_allowlist() {
    let ip = IpAddr::from([10, 0, 0, 1]);
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();
    assert!(
        allow_ip_with_policy(
            &[],
            &[],
            true,
            default_accept_params(),
            &mut prefix,
            &mut ip_buckets,
            ip
        ),
        "allowlist-only toggle must not block IPs when no CIDR allowlist is configured"
    );
}

#[test]
fn cidr_allowlist_enforced_when_present() {
    let ip = IpAddr::from([10, 0, 0, 1]);
    let other = IpAddr::from([10, 0, 1, 1]);
    let allow = parse_cidrs(&vec!["10.0.0.0/24".to_string()]);
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();
    assert!(
        allow_ip_with_policy(
            &allow,
            &[],
            false,
            default_accept_params(),
            &mut prefix,
            &mut ip_buckets,
            ip
        ),
        "IP inside allowlist CIDR should be accepted"
    );
    assert!(
        !allow_ip_with_policy(
            &allow,
            &[],
            false,
            default_accept_params(),
            &mut prefix,
            &mut ip_buckets,
            other
        ),
        "IP outside allowlist CIDR should be rejected"
    );
}

#[test]
fn ipv6_cidr_byte_boundary_is_respected() {
    let allow = parse_cidrs(&vec!["2001:db8::/64".to_string()]);
    let inside: IpAddr = "2001:db8::1".parse().expect("valid IPv6");
    let outside: IpAddr = "2001:db8:0:1::1".parse().expect("valid IPv6");
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();

    assert!(
        allow_ip_with_policy(
            &allow,
            &[],
            false,
            default_accept_params(),
            &mut prefix,
            &mut ip_buckets,
            inside
        ),
        "IPv6 address inside the /64 should be accepted"
    );
    assert!(
        !allow_ip_with_policy(
            &allow,
            &[],
            false,
            default_accept_params(),
            &mut prefix,
            &mut ip_buckets,
            outside
        ),
        "IPv6 address outside the /64 should be rejected"
    );
}

#[test]
fn prefix_bucket_throttles_before_per_ip() {
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();
    let params = accept_params_with(8, Duration::from_secs(1), Some(1.0), Some(5.0));

    assert!(
        allow_ip_with_policy(
            &[],
            &[],
            false,
            params,
            &mut prefix,
            &mut ip_buckets,
            IpAddr::from([192, 168, 10, 1])
        ),
        "first connection in prefix should pass"
    );
    assert!(
        !allow_ip_with_policy(
            &[],
            &[],
            false,
            params,
            &mut prefix,
            &mut ip_buckets,
            IpAddr::from([192, 168, 10, 2])
        ),
        "second connection in prefix should be throttled by prefix bucket before per-IP bucket"
    );
}

#[tokio::test(start_paused = true)]
async fn accept_idle_buckets_are_evicted() {
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();
    let params = accept_params_with(4, Duration::from_millis(5), Some(10.0), Some(10.0));
    let ip_a = IpAddr::from([10, 0, 0, 1]);
    let ip_b = IpAddr::from([10, 0, 1, 1]);

    assert!(allow_ip_with_policy(
        &[],
        &[],
        false,
        params,
        &mut prefix,
        &mut ip_buckets,
        ip_a
    ));
    assert_eq!(prefix.len(), 1);
    tokio::time::advance(Duration::from_millis(10)).await;
    assert!(allow_ip_with_policy(
        &[],
        &[],
        false,
        params,
        &mut prefix,
        &mut ip_buckets,
        ip_b
    ));
    assert!(
        prefix.len() <= 1 && ip_buckets.len() <= 1,
        "idle buckets should be evicted before inserting new ones"
    );
}

#[test]
fn allowlist_bypasses_throttle_state() {
    let allow = parse_cidrs(&vec!["10.1.0.0/24".to_string()]);
    let ip = IpAddr::from([10, 1, 0, 9]);
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();
    let params = accept_params_with(1, Duration::from_secs(30), Some(1.0), Some(1.0));

    assert!(allow_ip_with_policy(
        &allow,
        &[],
        false,
        params,
        &mut prefix,
        &mut ip_buckets,
        ip
    ));
    assert!(
        prefix.is_empty() && ip_buckets.is_empty(),
        "allowlisted IPs should bypass throttle buckets entirely"
    );
}

#[test]
fn accept_bucket_cap_enforced_under_churn() {
    let mut prefix = HashMap::new();
    let mut ip_buckets = HashMap::new();
    let params = accept_params_with(1, Duration::from_secs(60), None, Some(5.0));
    let evicted_before = accept_bucket_evictions_count();

    for octet in 1..20 {
        let _ = allow_ip_with_policy(
            &[],
            &[],
            false,
            params,
            &mut prefix,
            &mut ip_buckets,
            IpAddr::from([172, 16, 0, octet]),
        );
    }

    assert!(
        prefix.len() <= 1 && ip_buckets.len() <= 1,
        "bucket map must stay within configured cap"
    );
    assert!(
        accept_bucket_evictions_count() > evicted_before,
        "evictions counter should increase when cap forces churn"
    );
}

#[test]
fn trust_gossip_send_skips_when_disabled() {
    let _guard = trust_gossip_test_guard();
    let Some(mut network) = bare_network_with::<TrustGossipMsg>() else {
        return;
    };
    network.trust_gossip = false;

    let before = trust_skip_count("send", "local_capability_off");
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    network.post(Post {
        data: TrustGossipMsg,
        peer_id: peer_id.clone(),
        priority: Priority::Low,
    });
    network.broadcast(Broadcast {
        data: TrustGossipMsg,
        priority: Priority::Low,
    });

    let after = trust_skip_count("send", "local_capability_off");
    assert!(
        after >= before + 2,
        "post + broadcast should both be skipped when trust gossip is disabled (before={before}, after={after})"
    );
}

#[test]
fn peer_gossip_not_counted_as_trust_skip() {
    let _guard = trust_gossip_test_guard();
    let Some(mut network) = bare_network_with::<PeerGossipMsg>() else {
        return;
    };
    network.trust_gossip = false;

    let before = trust_skip_count("send", "local_capability_off");
    network.broadcast(Broadcast {
        data: PeerGossipMsg,
        priority: Priority::Low,
    });
    let after = trust_skip_count("send", "local_capability_off");

    assert_eq!(
        before, after,
        "peer gossip should not bump trust-gossip skip counters"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trust_gossip_recv_skips_when_local_capability_disabled() {
    let _guard = trust_gossip_test_guard();
    let Some(mut network) = bare_network_with::<TrustGossipMsg>() else {
        return;
    };
    network.trust_gossip = false;
    let peer = Peer::new(
        socket_addr!(127.0.0.1:200),
        KeyPair::random().public_key().clone(),
    );
    let payload = RelayMessage::new(
        peer.id().clone(),
        RelayTarget::Direct(network.self_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        TrustGossipMsg,
    );
    let msg = PeerMessage::new(peer, payload, 1);
    let before = trust_skip_count("recv", "local_capability_off");
    network.peer_message(msg).await;
    let after = trust_skip_count("recv", "local_capability_off");

    assert_eq!(
        after,
        before + 1,
        "local trust-gossip disablement should drop inbound frames"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trust_gossip_recv_skips_when_peer_lacks_capability() {
    let _guard = trust_gossip_test_guard();
    let Some(mut network) = bare_network_with::<TrustGossipMsg>() else {
        return;
    };
    let peer = Peer::new(
        socket_addr!(127.0.0.1:201),
        KeyPair::random().public_key().clone(),
    );
    let payload = RelayMessage::new(
        peer.id().clone(),
        RelayTarget::Direct(network.self_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        TrustGossipMsg,
    );
    let msg = PeerMessage::new(peer, payload, 1);
    let before = trust_skip_count("recv", "peer_capability_off");
    network.peer_message(msg).await;
    let after = trust_skip_count("recv", "peer_capability_off");

    assert_eq!(
        after,
        before + 1,
        "trust gossip from peers without negotiated support should be rejected"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_message_drops_mismatched_origin_without_hub() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    let (tx, mut rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 1));
    let incoming_peer = Peer::new(
        socket_addr!(127.0.0.1:202),
        KeyPair::random().public_key().clone(),
    );
    let origin = PeerId::from(KeyPair::random().public_key().clone());
    let payload = RelayMessage::new(
        origin,
        RelayTarget::Direct(network.self_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    );
    let msg = PeerMessage::new(incoming_peer, payload, 1);

    network.peer_message(msg).await;

    assert!(
        matches!(rx.try_recv(), Err(TryRecvError::Empty)),
        "mismatched origin should be dropped when not relaying from the hub"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_message_accepts_origin_signed_multi_hop_frame_from_selected_hub() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;
    let hub_key_pair = KeyPair::random();
    let hub_peer = Peer::new(
        socket_addr!(127.0.0.1:203),
        hub_key_pair.public_key().clone(),
    );
    network.relay_hub_peer = Some(hub_peer.id().clone());
    let (tx, mut rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 1));
    let origin_key_pair = KeyPair::random();
    let origin = PeerId::from(origin_key_pair.public_key().clone());
    let payload = RelayMessage::new_signed(
        &origin_key_pair,
        RelayTarget::Direct(network.self_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    )
    .forwarded_with_ttl(DEFAULT_RELAY_TTL - 1);
    let msg = PeerMessage::new(hub_peer, payload, 1);

    network.peer_message(msg).await;

    let received = rx.try_recv().expect("expected relay message");
    assert_eq!(
        received.peer.id(),
        &origin,
        "origin should be preserved when relaying through the hub"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_message_rejects_hub_rewritten_semantic_origin() {
    let Some(mut network) = bare_network_with::<DummyMsg>() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;
    let hub_key_pair = KeyPair::random();
    let hub_peer = Peer::new(
        socket_addr!(127.0.0.1:203),
        hub_key_pair.public_key().clone(),
    );
    network.relay_hub_peer = Some(hub_peer.id().clone());
    let (tx, mut rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages(Subscriber::new(tx, SubscriberFilter::All, 1));
    let mut forged = RelayMessage::new_signed(
        &hub_key_pair,
        RelayTarget::Direct(network.self_id.clone()),
        DEFAULT_RELAY_TTL,
        Priority::Low,
        DummyMsg,
    );
    forged.origin = PeerId::from(KeyPair::random().public_key().clone());

    network
        .peer_message(PeerMessage::new(hub_peer, forged, 1))
        .await;

    assert!(
        matches!(rx.try_recv(), Err(TryRecvError::Empty)),
        "a selected hub must not acquire semantic-origin signing authority"
    );
}

#[test]
fn relay_origin_signature_binds_payload_target_and_priority_but_not_ttl() {
    let origin_key_pair = KeyPair::random();
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let frame = RelayMessage::new_signed(
        &origin_key_pair,
        RelayTarget::Direct(target),
        DEFAULT_RELAY_TTL,
        Priority::High,
        TamperableMsg { tag: 7 },
    );
    frame
        .verify_origin_signature()
        .expect("fresh origin signature must verify");

    let forwarded = frame.forwarded_with_ttl(DEFAULT_RELAY_TTL - 1);
    forwarded
        .verify_origin_signature()
        .expect("TTL is mutable hop metadata outside the origin signature");

    let mut payload_tampered = frame.clone();
    payload_tampered.payload.tag = 8;
    assert!(payload_tampered.verify_origin_signature().is_err());

    let mut target_tampered = frame.clone();
    target_tampered.target = RelayTarget::Broadcast;
    assert!(target_tampered.verify_origin_signature().is_err());

    let mut priority_tampered = frame;
    priority_tampered.priority = Priority::Low;
    assert!(priority_tampered.verify_origin_signature().is_err());
}

#[test]
fn relay_routes_unconnected_spoke_posts_via_configured_hub() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.relay_mode = iroha_config::parameters::actual::RelayMode::Spoke;

    let hub_addr = socket_addr!(127.0.0.1:204);
    let hub_id = PeerId::from(KeyPair::random().public_key().clone());
    let target = PeerId::from(KeyPair::random().public_key().clone());

    network.relay_hub_addresses.push(hub_addr.clone());
    network
        .current_peers_addresses
        .push((hub_id.clone(), hub_addr.clone()));
    network.relay_trusted_peers.insert(hub_id.clone());
    network.current_topology.insert(hub_id.clone());
    let _hub_receivers = dummy_test_session_for(&mut network, hub_id.clone(), hub_addr, 20_400, 1);
    network
        .peers
        .get_mut(&hub_id)
        .expect("authenticated relay hub")
        .relay_role = RelayRole::Hub;
    network.relay_hub_peer = Some(hub_id.clone());

    assert_eq!(
        network.relay_route_for_unconnected_post_target(&target),
        Some(hub_id),
        "spoke mode should route unknown direct targets through the selected hub"
    );
}
