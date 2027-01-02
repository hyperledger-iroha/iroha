use std::sync::Arc;

use iroha_core::{
    NetworkMessage,
    gossiper::{GossipPlane, TransactionGossip},
    peers_gossiper::{PeerTrustGossip, PeersGossip},
    time::{TimePing, TimePong},
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::NetworkId;
use iroha_p2p::{
    TransportAdmissionClass,
    network::{
        SubscriberFilter,
        message::{ClassifyAdmission, ClassifyTopic, SubscriberRoute, Topic},
    },
};
use iroha_torii_shared::connect::{ConnectP2pMessageV1, ConnectSessionTerminatedV1};
use norito::streaming::{ControlErrorFrame, ControlFrame, ErrorCode};

use super::{
    EMERGENCY_FAST_SUBSCRIBER_CAP, RelayStartup, Shared, accepts_message, early_subscription,
    subscriptions_after_torii,
};

#[test]
fn both_transaction_planes_are_eligible_before_torii_on_the_rate_limited_low_route() {
    for (plane, topic) in [
        (GossipPlane::Public, Topic::TxGossip),
        (GossipPlane::Restricted, Topic::TxGossipRestricted),
    ] {
        let mut batch = TransactionGossip::new(Vec::new());
        batch.plane = plane;
        let message = NetworkMessage::TransactionGossiper(Arc::new(batch));

        assert_eq!(message.topic(), topic);
        assert_eq!(message.subscriber_route(), SubscriberRoute::General);
        assert_eq!(message.admission_class(), TransportAdmissionClass::Low);
        assert!(Shared::low_priority(&message));
        assert!(accepts_message(false, true, false, &message));
        assert!(!accepts_message(false, false, true, &message));
        assert!(accepts_message(true, false, false, &message));
    }
}

#[test]
fn commissioning_keeps_peer_trust_time_and_streaming_work_behind_torii() {
    let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"relay commissioning fixture",
    )));
    let messages = [
        NetworkMessage::PeersGossiper(Box::new(PeersGossip {
            peers: Default::default(),
            peer_capabilities: Default::default(),
        })),
        NetworkMessage::PeerTrustGossip(Box::new(PeerTrustGossip {
            network_id,
            trust: Vec::new(),
        })),
        NetworkMessage::TimePing(Box::new(TimePing { id: 1, t1_ms: 2 })),
        NetworkMessage::TimePong(Box::new(TimePong {
            id: 1,
            t2_ms: 2,
            t3_ms: 3,
        })),
        NetworkMessage::Health,
        NetworkMessage::Connect(Box::new(ConnectP2pMessageV1::SessionTerminated(
            ConnectSessionTerminatedV1 {
                sid: [0; 32],
                reason: String::from("closed"),
            },
        ))),
        NetworkMessage::StreamingControl(Box::new(ControlFrame::Error(ControlErrorFrame {
            code: ErrorCode::ProtocolViolation,
            message: String::from("fixture"),
        }))),
    ];
    for message in messages {
        assert!(
            !accepts_message(false, true, true, &message),
            "{:?}",
            message.topic()
        );
        assert!(
            accepts_message(true, false, false, &message),
            "{:?}",
            message.topic()
        );
    }
}

#[test]
fn sccp_shares_reach_the_worker_only_from_their_direct_sender() {
    use iroha_core::sumeragi::finality::outbound::service::MAX_PACKET_BYTES;
    use iroha_model_base::peer::Peer;
    use iroha_p2p::peer::message::PeerMessage;

    let bytes = Arc::new(vec![1, 2, 3]);
    let message = NetworkMessage::SccpShare(Arc::clone(&bytes));
    assert_eq!(message.admission_class(), TransportAdmissionClass::Low);
    assert!(Shared::low_priority(&message));
    assert!(!accepts_message(false, false, true, &message));
    assert!(accepts_message(true, false, false, &message));
    let peer = |seed| {
        let key =
            iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], iroha_crypto::Algorithm::MlDsa)
                .unwrap();
        Peer::new("127.0.0.1:2000".parse().unwrap(), key.public_key().clone())
    };
    let (direct, other) = (peer(1), peer(2));
    let guard = || {
        PeerMessage::new(direct.clone(), message.clone(), bytes.len())
            .into_parts()
            .4
    };
    let inbox = iroha_core::sumeragi::finality::outbound::service::Sender::default();
    super::relay_share(&inbox, other.id(), Arc::clone(&bytes), guard());
    for length in [0, MAX_PACKET_BYTES + 1] {
        super::relay_share(&inbox, direct.id(), Arc::new(vec![0; length]), guard());
    }
    assert_eq!(
        (inbox.waiting(other.id()), inbox.waiting(direct.id())),
        (0, 0)
    );
    super::relay_share(&inbox, direct.id(), Arc::clone(&bytes), guard());
    assert_eq!(
        (inbox.waiting(other.id()), inbox.waiting(direct.id())),
        (0, 1)
    );
}

#[test]
fn pq_beacon_only_accepts_direct_bounded_packets_when_enabled() {
    use iroha_core::sumeragi::pq_beacon::live;
    use iroha_model_base::peer::Peer;
    use iroha_p2p::peer::message::PeerMessage;

    let bytes = Arc::new(vec![1, 2, 3]);
    let message = NetworkMessage::PqBeacon(Arc::clone(&bytes));
    assert_eq!(message.topic(), Topic::TxGossipRestricted);
    assert_eq!(message.admission_class(), TransportAdmissionClass::Low);
    assert!(Shared::low_priority(&message));
    for started in [false, true] {
        assert!(accepts_message(started, false, true, &message));
        assert!(!accepts_message(started, true, false, &message));
    }
    let peer = |seed| {
        let key =
            iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], iroha_crypto::Algorithm::MlDsa)
                .unwrap();
        Peer::new("127.0.0.1:2000".parse().unwrap(), key.public_key().clone())
    };
    let direct = peer(1);
    let other = peer(2);
    let guard = || {
        PeerMessage::new(direct.clone(), message.clone(), bytes.len())
            .into_parts()
            .4
    };
    let (sender, mut receiver) = live::channel();
    super::relay_beacon(&sender, other.id(), Arc::clone(&bytes), guard());
    super::relay_beacon(
        &sender,
        direct.id(),
        Arc::new(vec![0; live::MAX_PACKET_BYTES + 1]),
        guard(),
    );
    assert!(receiver.try_recv().is_err());
    super::relay_beacon(&sender, direct.id(), Arc::clone(&bytes), guard());
    let (via, received, retained) = receiver.try_recv().unwrap();
    assert_eq!(&via, direct.id());
    assert_eq!(retained.authenticated_via(), &via);
    assert!(Arc::ptr_eq(&received, &bytes));
}

#[test]
fn early_startup_registers_one_bounded_low_fifo_across_both_phases() {
    let capacity = 7;
    let early = early_subscription(RelayStartup::EarlyLow, capacity)
        .expect("pre-Torii normal subscription");
    assert_eq!(
        early,
        (
            SubscriberFilter::semantic_class(TransportAdmissionClass::Low),
            capacity
        )
    );

    let late = subscriptions_after_torii(RelayStartup::EarlyLow, capacity);
    let subscriptions: Vec<_> = std::iter::once(early).chain(late).collect();
    assert_eq!(subscriptions.len(), TransportAdmissionClass::ALL.len());
    for class in TransportAdmissionClass::ALL {
        let expected = (SubscriberFilter::semantic_class(class), capacity);
        assert_eq!(
            subscriptions
                .iter()
                .filter(|entry| **entry == expected)
                .count(),
            1,
            "{class:?}"
        );
    }
}

#[test]
fn ordinary_daemon_registers_all_original_classes_after_torii() {
    let capacity = 7;
    assert!(early_subscription(RelayStartup::Ordinary, capacity).is_none());
    let expected: Vec<_> = TransportAdmissionClass::ALL
        .into_iter()
        .map(|class| (SubscriberFilter::semantic_class(class), capacity))
        .collect();
    assert_eq!(
        subscriptions_after_torii(RelayStartup::Ordinary, capacity),
        expected
    );
}

#[test]
fn emergency_fast_waits_for_torii_and_registers_only_the_bounded_peer_trust_filter() {
    let capacity = 7;
    assert!(early_subscription(RelayStartup::EmergencyFast, capacity).is_none());
    assert_eq!(
        subscriptions_after_torii(RelayStartup::EmergencyFast, capacity),
        vec![(
            SubscriberFilter::topics([Topic::PeerGossip, Topic::TrustGossip]),
            EMERGENCY_FAST_SUBSCRIBER_CAP
        )]
    );
}

#[test]
fn daemon_commissions_the_relay_before_gateway_capture_then_opens_it_at_torii() {
    let startup = include_str!("../main.rs")
        .split_once("async fn activate_with_runtime_deps(")
        .expect("node activation entry")
        .1
        .split_once("pub fn soracloud_runtime(")
        .expect("end of node activation")
        .0;
    let mut remaining = startup;
    for milestone in [
        "TransactionGossiper::from_config(",
        ".commission(managed_launch, supervisor.shutdown_signal())",
        "supervisor.monitor_named(\"network_relay\", task::spawn(relay_task))",
        "sorafs_stream_token_gateway_runtime::prepare_capture(",
        "torii.start(",
        "torii_started.send(())",
    ] {
        remaining = remaining
            .split_once(milestone)
            .unwrap_or_else(|| {
                panic!("missing or out-of-order node activation milestone {milestone}")
            })
            .1;
    }
}
