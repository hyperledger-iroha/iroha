//! A full connection table must stay open to the peers that a node needs.
use super::*;

type Network = NetworkBase<DummyMsg, ChaCha20Poly1305>;

/// Offer one accepted connection and return its eviction notice if it was admitted.
fn ask(network: &mut Network, conn_id: ConnectionId, ip: &str) -> Option<oneshot::Receiver<()>> {
    let (evict, evicted) = oneshot::channel();
    let (reply, mut admitted) = oneshot::channel();
    network.handle_service_message(ServiceMessage::InboundAsk {
        conn_id,
        remote_addr: (ip.parse::<IpAddr>().expect("source address"), 40_000).into(),
        evict,
        reply,
    });
    admitted
        .try_recv()
        .expect("admission answers at once")
        .then_some(evicted)
}

/// Let `count` connections of one source fill the table.
fn fill(network: &mut Network, count: u64, ip: &str) -> Vec<oneshot::Receiver<()>> {
    let held = (0..count)
        .map(|offset| ask(network, 500 + offset, ip).expect("a free slot"))
        .collect();
    held
}

#[test]
fn a_source_that_fills_the_table_yields_to_other_sources() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(4);
    let mut held = fill(&mut network, 4, "192.0.2.1");

    assert!(
        ask(&mut network, 600, "192.0.2.1").is_none(),
        "one source cannot recycle its own slots"
    );
    let mut newcomer = ask(&mut network, 601, "198.51.100.1").expect("another source gets a slot");
    assert_eq!(held[0].try_recv(), Ok(()), "the oldest connection ends");
    assert!(!network.incoming_pending.contains_key(&500));
    assert_eq!(network.incoming_pending.len(), 4, "the cap is unchanged");

    // The late notice of the evicted connection does not release anybody's slot.
    network.handle_service_message(ServiceMessage::InboundCancelled(500));
    assert_eq!(network.incoming_pending.len(), 4);

    assert!(ask(&mut network, 602, "192.0.2.1").is_none());
    assert_eq!(
        newcomer.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
}

#[test]
fn the_incoming_cap_is_shared_like_the_total_cap() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_incoming = Some(3);
    let mut held: Vec<_> = (0..3)
        .map(|offset| ask(&mut network, 500 + offset, "2001:db8:1:1::1").expect("a free slot"))
        .collect();
    assert!(ask(&mut network, 600, "192.0.2.1").is_some());
    assert_eq!(held[0].try_recv(), Ok(()));
    assert_eq!(network.incoming_pending.len(), 3);
}

#[test]
fn a_refused_address_cannot_displace_a_connection() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(4);
    network.deny_nets = admission::parse_cidrs(&["198.51.100.0/24".to_owned()]).expect("CIDR");
    let mut held = fill(&mut network, 4, "192.0.2.1");
    assert!(ask(&mut network, 600, "198.51.100.1").is_none());
    for evicted in &mut held {
        assert_eq!(evicted.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    }
}

/// Prove an identity on a pending connection and return its stop request.
fn identify(network: &mut Network, conn_id: ConnectionId, peer: Peer) -> watch::Receiver<bool> {
    let (cancel, cancelled) = watch::channel(false);
    let (reply, mut permit) = oneshot::channel();
    network.peer_authenticated(Authenticated {
        peer,
        connection_id: conn_id,
        session: [1; Hash::LENGTH],
        relay_role: RelayRole::Disabled,
        cancel,
        reply,
    });
    assert!(permit.try_recv().is_ok());
    cancelled
}

#[test]
fn a_topology_member_keeps_its_slot_once_identified() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    let _held = fill(&mut network, 1, "192.0.2.1");
    let member = test_peer(socket_addr!(192.0.2.1:1337));
    network.current_topology.insert(member.id().clone());
    let cancelled = identify(&mut network, 500, member);
    network.reclaim_inbound_slot(None);
    assert!(network.incoming_pending.contains_key(&500));
    assert!(!*cancelled.borrow());
}

#[test]
fn a_connection_from_the_address_of_a_topology_member_keeps_its_slot() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(4);
    let member = test_peer(socket_addr!(192.0.2.1:1337));
    network.current_topology.insert(member.id().clone());
    network
        .current_peers_addresses
        .push((member.id().clone(), member.address().clone()));
    let mut held = fill(&mut network, 3, "192.0.2.1");
    held.extend(ask(&mut network, 510, "203.0.113.1"));
    assert!(ask(&mut network, 600, "198.51.100.1").is_none());
    network.reclaim_inbound_slot(None);
    assert_eq!(held.pop().expect("four slots").try_recv(), Ok(()));
    network.reclaim_inbound_slot(None);
    for evicted in &mut held {
        assert_eq!(evicted.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    }
}

/// A topology member whose address is configured by host name.
fn host_member(network: &mut Network) -> Peer {
    let member = test_peer(SocketAddr::Host(iroha_primitives::addr::SocketAddrHost {
        host: "validator.example".into(),
        port: 1337,
    }));
    network.current_topology.insert(member.id().clone());
    network
        .current_peers_addresses
        .push((member.id().clone(), member.address().clone()));
    member
}

/// Let `peer` prove its identity on a connection from `ip` that ends at once.
fn visit(network: &mut Network, peer: &Peer, ip: &str) {
    let conn_id = 400;
    let _evicted = ask(network, conn_id, ip).expect("a free slot");
    identify(network, conn_id, peer.clone());
    network.peer_terminated(Terminated {
        peer: None,
        conn_id,
    });
    assert!(network.incoming_pending.is_empty());
}

#[test]
fn a_member_configured_by_host_name_is_expected_back_where_it_was_last() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(4);
    let member = host_member(&mut network);
    visit(&mut network, &member, "192.0.2.1");

    // It connects again. Then its neighbours fill the table.
    let mut expected = ask(&mut network, 500, "192.0.2.1").expect("a free slot");
    let mut neighbours: Vec<_> = [(501, "192.0.2.2"), (502, "192.0.2.3"), (503, "192.0.2.4")]
        .into_iter()
        .map(|(conn_id, ip)| ask(&mut network, conn_id, ip).expect("a free slot"))
        .collect();
    let newcomers = [(600, "198.51.100.1"), (601, "203.0.113.1")];
    for ((conn_id, ip), neighbour) in newcomers.into_iter().zip(&mut neighbours) {
        assert!(ask(&mut network, conn_id, ip).is_some());
        assert_eq!(neighbour.try_recv(), Ok(()));
        assert_eq!(
            expected.try_recv(),
            Err(oneshot::error::TryRecvError::Empty),
            "the oldest connection of the fullest site belongs to the member"
        );
    }

    // This node's dials take the other three slots first, but this one does not stop them.
    for left in [3, 2, 1] {
        network.reclaim_inbound_slot(None);
        assert_eq!(network.incoming_pending.len(), left);
    }
    assert_eq!(
        expected.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
    network.reclaim_inbound_slot(None);
    assert_eq!(expected.try_recv(), Ok(()));
}

#[test]
fn a_member_that_is_away_accounts_for_one_slot() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(4);
    let member = host_member(&mut network);
    visit(&mut network, &member, "192.0.2.1");

    // Silent connections from there still make room. Only the newest one stays.
    let mut held = fill(&mut network, 4, "192.0.2.1");
    let newcomers = [
        (600, "198.51.100.1"),
        (601, "203.0.113.1"),
        (602, "100.64.0.1"),
    ];
    for ((conn_id, ip), silent) in newcomers.into_iter().zip(&mut held) {
        assert!(ask(&mut network, conn_id, ip).is_some());
        assert_eq!(silent.try_recv(), Ok(()));
    }
    assert!(ask(&mut network, 700, "100.65.0.1").is_none());
    assert_eq!(held[3].try_recv(), Err(oneshot::error::TryRecvError::Empty));
}

#[test]
fn a_member_that_is_here_accounts_for_no_other_connection() {
    for connected in [false, true] {
        let Some(mut network) = bare_network() else {
            return;
        };
        network.max_total_connections = Some(3);
        let member = host_member(&mut network);
        let (handle, _receivers) = test_wire_peer_handle::<DummyMsg>(1);
        if connected {
            visit(&mut network, &member, "192.0.2.1");
            let (id, address) = (member.id().clone(), member.address().clone());
            insert_dummy_ref_peer(&mut network, id, address, 70, handle);
        } else {
            assert!(ask(&mut network, 400, "192.0.2.1").is_some());
            identify(&mut network, 400, member);
        }
        let mut same_address = ask(&mut network, 500, "192.0.2.1").expect("a free slot");
        assert!(ask(&mut network, 501, "192.0.2.2").is_some());
        assert!(ask(&mut network, 600, "198.51.100.1").is_some());
        assert_eq!(same_address.try_recv(), Ok(()), "connected: {connected}");
    }
}

#[test]
fn neither_an_observer_nor_a_former_member_is_expected_back() {
    for former_member in [false, true] {
        let Some(mut network) = bare_network() else {
            return;
        };
        network.max_total_connections = Some(2);
        let peer = if former_member {
            host_member(&mut network)
        } else {
            test_peer(socket_addr!(192.0.2.1:1337))
        };
        visit(&mut network, &peer, "192.0.2.1");
        network.current_topology.remove(peer.id());
        let mut back = ask(&mut network, 500, "192.0.2.1").expect("a free slot");
        assert!(ask(&mut network, 501, "192.0.2.2").is_some());
        assert!(ask(&mut network, 600, "198.51.100.1").is_some());
        assert_eq!(back.try_recv(), Ok(()), "former member: {former_member}");
    }
}

#[test]
fn an_identity_that_does_not_finish_joining_yields_after_its_teardown() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(1);
    let mut held = fill(&mut network, 1, "192.0.2.1");
    let peer = test_peer(socket_addr!(192.0.2.1:1337));
    let cancelled = identify(&mut network, 500, peer.clone());
    network.reclaim_inbound_slot(None);
    assert!(*cancelled.borrow());
    assert_eq!(
        held[0].try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    );
    assert!(network.exceeds_caps(), "its teardown still owns resources");
    network.peer_terminated(Terminated {
        peer: Some(peer),
        conn_id: 500,
    });
    assert!(!network.exceeds_caps());
}

#[tokio::test]
async fn unauthenticated_connections_cannot_block_a_dial_to_a_topology_member() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(4);
    let mut held = fill(&mut network, 4, "192.0.2.1");
    let due = test_peer(socket_addr!(127.0.0.1:45681));
    network.current_topology.insert(due.id().clone());
    network
        .current_peers_addresses
        .push((due.id().clone(), due.address().clone()));
    let now = tokio::time::Instant::now();
    network.pending_connects.push((now, due.clone()));

    network.process_pending_connects();
    assert!(network.connecting_peers.values().any(|peer| peer == &due));
    assert_eq!(held[0].try_recv(), Ok(()));
    assert_eq!(network.incoming_pending.len(), 3);
    assert!(network.exceeds_caps(), "the dial uses the freed slot only");

    // A dial in progress must not take one slot after another.
    network.pending_connects.push((now, due));
    network.process_pending_connects();
    assert_eq!(network.incoming_pending.len(), 3);
}

#[test]
fn observers_yield_to_dials_but_never_to_newcomers_and_members_never_yield() {
    let Some(mut network) = bare_network() else {
        return;
    };
    network.max_total_connections = Some(2);
    let source = InboundSource::new("192.0.2.1".parse().expect("source address"));
    let mut receivers = Vec::new();
    for conn_id in [70, 71] {
        let peer = test_peer(socket_addr!(192.0.2.1:1337));
        let (handle, receiver) = test_wire_peer_handle::<DummyMsg>(1);
        let (id, address) = (peer.id().clone(), peer.address().clone());
        insert_dummy_ref_peer(&mut network, id, address, conn_id, handle);
        network.incoming_active.insert(conn_id, source);
        receivers.push(receiver);
    }
    // The nodes of one data space often share a site. Strangers from other sites, who have proved
    // nothing, must not end the live sessions of such a committee.
    for (conn_id, ip) in [(600, "198.51.100.1"), (601, "203.0.113.1")] {
        assert!(ask(&mut network, conn_id, ip).is_none());
    }
    assert!(network.terminating_connections.is_empty());
    assert_eq!(network.peers.len(), 2);

    network.reclaim_inbound_slot(None);
    assert!(receivers[0].termination_requested());
    assert!(
        network.exceeds_caps(),
        "a leaving peer counts against the total cap until its teardown ends"
    );
    network.reclaim_inbound_slot(None);
    assert!(
        !receivers[1].termination_requested(),
        "one departure at a time"
    );
    network.peer_terminated(Terminated {
        peer: None,
        conn_id: 70,
    });
    assert!(!network.exceeds_caps());
    network.reclaim_inbound_slot(None);
    assert!(
        !receivers[1].termination_requested(),
        "repeated dials to a dead validator must not end one session after another"
    );

    // The remaining peer becomes a validator, which not even a dial displaces.
    network.observer_eviction_not_before = tokio::time::Instant::now();
    let member = network.peers.keys().next().expect("one peer").clone();
    network.current_topology.insert(member);
    network.reclaim_inbound_slot(None);
    assert!(!receivers[1].termination_requested());
}
