use std::collections::{BTreeSet, HashSet};
use std::sync::{Mutex, OnceLock};

use iroha_crypto::{KeyPair, encryption::ChaCha20Poly1305};
use iroha_primitives::addr::socket_addr;
use norito::codec::DecodeAll;
use rand::{SeedableRng, rngs::StdRng};
use soranet_pq::generate_mldsa_keypair_from_os as generate_mldsa_keypair;
use tokio::sync::mpsc::error::TryRecvError;

use super::handle_update_tests::handle_with_network_receivers;
use super::*;

#[derive(Clone, Debug, Decode, Encode)]
struct DummyMsg;

#[derive(Clone, Debug, Decode, Encode)]
struct TamperableMsg {
    tag: u8,
}

impl message::ClassifyTopic for DummyMsg {
    fn progress_reconstruction(&self) -> message::ProgressReconstruction {
        message::ProgressReconstruction::Retransmit
    }
}
impl message::ClassifyTopic for Vec<u8> {}

#[derive(Clone, Copy, Debug, Decode, Encode, PartialEq, Eq)]
struct SafetyMsg(u8);

impl message::ClassifyTopic for SafetyMsg {
    fn topic(&self) -> message::Topic {
        message::Topic::ConsensusSafety
    }

    fn progress_reconstruction(&self) -> message::ProgressReconstruction {
        message::ProgressReconstruction::Retransmit
    }
}

#[derive(Clone, Copy, Debug, Decode, Encode)]
struct TrustGossipMsg;

impl message::ClassifyTopic for TrustGossipMsg {
    fn topic(&self) -> message::Topic {
        message::Topic::TrustGossip
    }
}

#[derive(Clone, Copy, Debug, Decode, Encode)]
struct PeerGossipMsg;

impl message::ClassifyTopic for PeerGossipMsg {
    fn topic(&self) -> message::Topic {
        message::Topic::PeerGossip
    }
}

#[derive(Clone, Copy, Debug, Decode, Encode)]
enum TopicMsg {
    Trust,
    Peer,
}

impl message::ClassifyTopic for TopicMsg {
    fn topic(&self) -> message::Topic {
        match self {
            Self::Trust => message::Topic::TrustGossip,
            Self::Peer => message::Topic::PeerGossip,
        }
    }
}

#[derive(Clone, Copy, Debug, Decode, Encode, PartialEq, Eq)]
enum RouteMsg {
    Control,
    Lane,
}

impl message::ClassifyTopic for RouteMsg {
    fn topic(&self) -> message::Topic {
        match self {
            Self::Control => message::Topic::Control,
            Self::Lane => message::Topic::Consensus,
        }
    }

    fn progress_reconstruction(&self) -> message::ProgressReconstruction {
        match self {
            Self::Lane => message::ProgressReconstruction::Retransmit,
            Self::Control => message::ProgressReconstruction::Exact,
        }
    }
}

#[test]
fn reliable_progress_class_matches_actor_reservations_exactly() {
    use message::{SubscriberRoute as Route, Topic};

    for (topic, route, expected) in [
        (
            Topic::ConsensusSafety,
            Route::General,
            Some(ReliableProgressClass::Safety),
        ),
        (
            Topic::Consensus,
            Route::General,
            Some(ReliableProgressClass::Lane),
        ),
        (
            Topic::ConsensusPayload,
            Route::General,
            Some(ReliableProgressClass::Bulk),
        ),
        (
            Topic::ConsensusChunk,
            Route::General,
            Some(ReliableProgressClass::Bulk),
        ),
        (
            Topic::BlockSync,
            Route::General,
            Some(ReliableProgressClass::Bulk),
        ),
        (Topic::Control, Route::General, None),
        (Topic::Health, Route::General, None),
        (Topic::Other, Route::General, None),
    ] {
        assert_eq!(reliable_progress_class(topic, route), expected);
        assert_eq!(is_reliable_progress_route(topic, route), expected.is_some());
        assert_eq!(
            ActorProgressClass::for_route(topic, route),
            expected.map(|class| match class {
                ReliableProgressClass::Safety => ActorProgressClass::Safety,
                ReliableProgressClass::Lane => ActorProgressClass::Lane,
                ReliableProgressClass::Bulk => ActorProgressClass::Bulk,
            })
        );
    }
}

#[derive(Clone, Copy, Debug, Decode, Encode, PartialEq, Eq)]
enum DeferredProgressMsg {
    Safety(u8),
    BlockSync(u8),
    Lane(u8),
    Chunk(u8),
}

impl message::ClassifyTopic for DeferredProgressMsg {
    fn topic(&self) -> message::Topic {
        match self {
            Self::Safety(_) => message::Topic::ConsensusSafety,
            Self::BlockSync(_) => message::Topic::BlockSync,
            Self::Lane(_) => message::Topic::Consensus,
            Self::Chunk(_) => message::Topic::ConsensusChunk,
        }
    }

    fn progress_reconstruction(&self) -> message::ProgressReconstruction {
        message::ProgressReconstruction::Retransmit
    }
}

macro_rules! impl_decode_from_slice_via_codec {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl<'a> norito::core::DecodeFromSlice<'a> for $ty {
                fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
                    let mut slice = bytes;
                    let value = <Self as DecodeAll>::decode_all(&mut slice).map_err(|error| {
                        norito::core::Error::Message(format!("codec decode error: {error}"))
                    })?;
                    Ok((value, bytes.len() - slice.len()))
                }
            }
        )+
    };
}

impl_decode_from_slice_via_codec!(
    DummyMsg,
    SafetyMsg,
    TrustGossipMsg,
    PeerGossipMsg,
    TopicMsg,
    RouteMsg,
    DeferredProgressMsg
);

fn admitted_test_network_message<T>(message: NetworkMessage<T>) -> AdmittedNetworkMessage<T> {
    let budget = NetworkActorByteBudget::new(1, 0).expect("test actor budget");
    let lease = budget
        .try_reserve(1, false)
        .expect("fresh test actor budget must admit one byte");
    AdmittedNetworkMessage::new(message, lease)
}

#[test]
fn connect_attempt_jitter_is_stable_and_bounded() {
    let self_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let addr = socket_addr!(127.0.0.1:34567);
    let upper_ms = 25;

    let jitter = connect_attempt_jitter_ms(
        &self_id,
        &peer_id,
        &addr,
        3,
        Duration::from_millis(50),
        upper_ms,
    );

    assert_eq!(
        jitter,
        connect_attempt_jitter_ms(
            &self_id,
            &peer_id,
            &addr,
            3,
            Duration::from_millis(50),
            upper_ms,
        )
    );
    assert!(jitter <= upper_ms);
    assert_eq!(
        connect_attempt_jitter_ms(&self_id, &peer_id, &addr, 3, Duration::from_millis(50), 0,),
        0
    );
}

#[test]
fn reconnect_backoff_jitter_is_stable_and_bounded() {
    let self_id = PeerId::from(KeyPair::random().public_key().clone());
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let addr = socket_addr!(127.0.0.1:45678);
    let upper_ms = 250;

    let jitter = reconnect_backoff_jitter_ms(
        &self_id,
        &peer_id,
        &addr,
        Duration::from_millis(100),
        Duration::from_millis(200),
        upper_ms,
    );

    assert_eq!(
        jitter,
        reconnect_backoff_jitter_ms(
            &self_id,
            &peer_id,
            &addr,
            Duration::from_millis(100),
            Duration::from_millis(200),
            upper_ms,
        )
    );
    assert!(jitter <= upper_ms);
    assert_eq!(
        reconnect_backoff_jitter_ms(
            &self_id,
            &peer_id,
            &addr,
            Duration::from_millis(100),
            Duration::from_millis(200),
            0,
        ),
        0
    );
}

#[test]
fn trust_gossip_allowed_blocks_when_disabled() {
    assert!(trust_gossip_allowed(
        message::Topic::PeerGossip,
        /*trust_gossip=*/ false
    ));
    assert!(trust_gossip_allowed(
        message::Topic::PeerGossip,
        /*trust_gossip=*/ true
    ));
    assert!(trust_gossip_allowed(
        message::Topic::TrustGossip,
        /*trust_gossip=*/ true
    ));
    assert!(!trust_gossip_allowed(
        message::Topic::TrustGossip,
        /*trust_gossip=*/ false
    ));
}

#[test]
fn subscriber_filter_routes_topics() {
    let Some(mut network) = bare_network_with::<TopicMsg>() else {
        return;
    };
    let (trust_tx, mut trust_rx) = mpsc::channel(1);
    let (peer_tx, mut peer_rx) = mpsc::channel(1);

    network.subscribe_to_peers_messages(Subscriber::new(
        trust_tx,
        SubscriberFilter::topics([message::Topic::TrustGossip]),
        1,
    ));
    network.subscribe_to_peers_messages(Subscriber::new(
        peer_tx,
        SubscriberFilter::topics([message::Topic::PeerGossip]),
        1,
    ));

    let peer = Peer::new(
        socket_addr!(127.0.0.1:202),
        KeyPair::random().public_key().clone(),
    );

    network.dispatch_to_subscribers(PeerMessage::new(peer.clone(), TopicMsg::Trust, 1));
    assert!(matches!(trust_rx.try_recv(), Ok(msg) if matches!(msg.payload, TopicMsg::Trust)));
    assert!(matches!(peer_rx.try_recv(), Err(TryRecvError::Empty)));

    network.dispatch_to_subscribers(PeerMessage::new(peer, TopicMsg::Peer, 1));
    assert!(matches!(peer_rx.try_recv(), Ok(msg) if matches!(msg.payload, TopicMsg::Peer)));
    assert!(matches!(trust_rx.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn peer_message_channel_honors_capacity() {
    let cap = core::num::NonZeroUsize::new(2).expect("nonzero");
    let (tx, _rx) = peer_message_channel::<DummyMsg>(cap);

    let peer = Peer::new(
        socket_addr!(127.0.0.1:0),
        KeyPair::random().public_key().clone(),
    );
    let origin = PeerId::from(KeyPair::random().public_key().clone());
    let payload = RelayMessage::new(
        origin,
        RelayTarget::Broadcast,
        DEFAULT_RELAY_TTL,
        Priority::High,
        DummyMsg,
    );
    let msg = PeerMessage::new(peer, payload, 1);

    assert!(
        tx.try_send(msg.try_clone_retained().expect("synthetic clone"))
            .is_ok()
    );
    assert!(
        tx.try_send(msg.try_clone_retained().expect("synthetic clone"))
            .is_ok()
    );
    assert!(matches!(
        tx.try_send(msg),
        Err(tokio::sync::mpsc::error::TrySendError::Full(_))
    ));
}

#[test]
fn reply_route_survives_peer_message_clone_mapping_and_split() {
    let owner = Arc::new(());
    let transport = Peer::new(
        socket_addr!(127.0.0.1:12001),
        KeyPair::random().public_key().clone(),
    );
    let semantic_origin = Peer::new(
        socket_addr!(127.0.0.1:12002),
        KeyPair::random().public_key().clone(),
    );
    let tenure = test_reply_tenure(&owner, transport.id().clone(), 17, 3);
    let route = NetworkReplyRoute::new(semantic_origin.id().clone(), tenure, 9);
    let mut message = PeerMessage::new_for_connection(transport.clone(), DummyMsg, 19, 17);
    message.set_reply_route(route.clone());

    let cloned = message
        .try_clone_retained()
        .expect("an unretained authenticated test message can be cloned");
    let cloned_route = cloned
        .reply_route()
        .expect("subscriber clone preserves the exact reply route");
    assert!(cloned_route.same_tenure(&route));
    assert!(cloned_route.same_delivery(&route));
    assert_eq!(cloned_route.source_key(), route.source_key());

    let mapped = message.map_payload(semantic_origin.clone(), |DummyMsg| DummyMsg);
    let (mapped_peer, authenticated_via, DummyMsg, payload_bytes, mapped_route, guard) =
        mapped.into_parts_with_reply_route();
    assert_eq!(mapped_peer.id(), semantic_origin.id());
    assert_eq!(&authenticated_via, transport.id());
    assert_eq!(guard.authenticated_via(), transport.id());
    assert_eq!(payload_bytes, 19);
    let mapped_route = mapped_route.expect("payload mapping and split preserve the route");
    assert!(mapped_route.is_authenticated_via(transport.id()));
    assert!(!mapped_route.is_authenticated_via(semantic_origin.id()));
    assert!(mapped_route.same_delivery(&route));
    assert_eq!(mapped_route.source_key(), route.source_key());

    let mut released = PeerMessage::new(semantic_origin.clone(), DummyMsg, 19);
    released
        .reattach_reply_route(mapped_route.clone())
        .expect("bounded release restores the opaque live route");
    assert_eq!(released.authenticated_via(), transport.id());
    mapped_route.tenure.cancel();
    let mut stale_release = PeerMessage::new(semantic_origin, DummyMsg, 19);
    assert!(
        stale_release.reattach_reply_route(mapped_route).is_err(),
        "a retired transport tenure cannot cross a local hold/release boundary"
    );

    let synthetic = PeerMessage::new(transport, DummyMsg, 1);
    assert!(synthetic.reply_route().is_none());
}

#[test]
fn peer_message_rehydration_rejects_second_reply_route_without_retargeting() {
    let owner = Arc::new(());
    let transport_a = Peer::new(
        socket_addr!(127.0.0.1:12003),
        KeyPair::random().public_key().clone(),
    );
    let transport_b = Peer::new(
        socket_addr!(127.0.0.1:12004),
        KeyPair::random().public_key().clone(),
    );
    let semantic_origin = Peer::new(
        socket_addr!(127.0.0.1:12005),
        KeyPair::random().public_key().clone(),
    );
    let original = NetworkReplyRoute::new(
        semantic_origin.id().clone(),
        test_reply_tenure(&owner, transport_a.id().clone(), 31, 7),
        41,
    );
    let candidate = NetworkReplyRoute::new(
        semantic_origin.id().clone(),
        test_reply_tenure(&owner, transport_b.id().clone(), 32, 8),
        42,
    );
    let mut released = PeerMessage::new(semantic_origin, DummyMsg, 23);
    released
        .reattach_reply_route(original.clone())
        .expect("first bounded rehydration attaches the exact capability");

    let returned = released
        .reattach_reply_route(candidate.clone())
        .expect_err("rehydration cannot overwrite an attached capability");
    let retained = released
        .reply_route()
        .expect("failed replacement preserves the original capability");
    assert!(retained.same_delivery(&original));
    assert!(retained.same_tenure(&original));
    assert_eq!(released.authenticated_via(), transport_a.id());
    assert!(returned.same_delivery(&candidate));
    assert!(returned.same_tenure(&candidate));
    assert!(returned.is_authenticated_via(transport_b.id()));
    assert!(!returned.same_delivery(retained));
}

#[tokio::test(flavor = "current_thread")]
async fn peer_message_mints_actor_global_delivery_ordinals_across_connection_tenures() {
    let Some(mut network) = bare_network_with::<SafetyMsg>() else {
        return;
    };
    let (subscriber_tx, mut subscriber_rx) = mpsc::channel(2);
    network.subscribe_to_peers_messages(Subscriber::new(subscriber_tx, SubscriberFilter::All, 2));

    let source_key_pair = KeyPair::random();
    let source = Peer::new(
        socket_addr!(127.0.0.1:12003),
        source_key_pair.public_key().clone(),
    );
    let retired_connection = 501;
    let current_connection = 502;
    let (current_handle, _current_receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<SafetyMsg>>(1);
    insert_ref_peer(
        &mut network,
        source.id().clone(),
        source.address().clone(),
        current_connection,
        current_handle,
        true,
    );
    let retired_tenure = test_reply_tenure(
        &network.reply_route_owner,
        source.id().clone(),
        retired_connection,
        2,
    );
    let current_tenure = test_reply_tenure(
        &network.reply_route_owner,
        source.id().clone(),
        current_connection,
        3,
    );
    assert!(
        network
            .reply_route_tenures
            .insert(retired_connection, retired_tenure)
            .is_none()
    );
    assert!(
        network
            .reply_route_tenures
            .insert(current_connection, current_tenure)
            .is_none()
    );
    network.next_reply_delivery_ordinal = 40;
    let local_target = network.self_id.clone();

    network
        .peer_message(PeerMessage::new_for_connection(
            source.clone(),
            RelayMessage::new_signed(
                &source_key_pair,
                RelayTarget::Direct(local_target.clone()),
                DEFAULT_RELAY_TTL,
                Priority::High,
                SafetyMsg(1),
            ),
            1,
            retired_connection,
        ))
        .await;
    let retired_delivery = subscriber_rx
        .try_recv()
        .expect("draining authenticated tenure reaches its subscriber");
    let retired_route = retired_delivery
        .reply_route()
        .expect("draining authenticated tenure receives a reply capability")
        .clone();

    network
        .peer_message(PeerMessage::new_for_connection(
            source.clone(),
            RelayMessage::new_signed(
                &source_key_pair,
                RelayTarget::Direct(local_target),
                DEFAULT_RELAY_TTL,
                Priority::High,
                SafetyMsg(2),
            ),
            1,
            current_connection,
        ))
        .await;
    let current_delivery = subscriber_rx
        .try_recv()
        .expect("current authenticated tenure reaches its subscriber");
    let current_route = current_delivery
        .reply_route()
        .expect("current authenticated tenure receives a reply capability")
        .clone();

    assert_eq!(retired_route.delivery_ordinal, 40);
    assert_eq!(current_route.delivery_ordinal, 41);
    assert_eq!(network.next_reply_delivery_ordinal, 42);
    assert_eq!(retired_route.tenure.connection_ordinal, 2);
    assert_eq!(current_route.tenure.connection_ordinal, 3);
    assert!(!retired_route.same_tenure(&current_route));
    assert_eq!(retired_route.source_key(), current_route.source_key());
}

#[test]
fn reply_source_key_groups_relay_origins_and_orders_actor_instances() {
    let owner = Arc::new(());
    let other_owner = Arc::new(());
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let other_delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let origin_a = PeerId::from(KeyPair::random().public_key().clone());
    let origin_b = PeerId::from(KeyPair::random().public_key().clone());
    let shared_tenure = test_reply_tenure(&owner, delivery_peer.clone(), 21, 7);
    let route_a = NetworkReplyRoute::new(origin_a, Arc::clone(&shared_tenure), 0);
    let route_b = NetworkReplyRoute::new(origin_b, shared_tenure, 1);
    let other_source = NetworkReplyRoute::new(
        route_a.semantic_target().clone(),
        test_reply_tenure(&owner, other_delivery_peer, 22, 8),
        2,
    );
    let other_actor = NetworkReplyRoute::new(
        route_a.semantic_target().clone(),
        test_reply_tenure(&other_owner, delivery_peer, 23, 0),
        0,
    );

    assert_eq!(
        route_a.source_key(),
        route_b.source_key(),
        "many semantic origins behind one authenticated hub share fairness"
    );
    assert!(
        route_a.same_tenure(&route_b),
        "one relay tenure may authenticate several semantic origins"
    );
    assert_ne!(route_a.source_key(), other_source.source_key());
    assert_ne!(route_a.source_key(), other_actor.source_key());

    let hash_keys = HashSet::from([
        route_a.source_key(),
        route_b.source_key(),
        other_source.source_key(),
        other_actor.source_key(),
    ]);
    let tree_keys = BTreeSet::from([
        route_a.source_key(),
        route_b.source_key(),
        other_source.source_key(),
        other_actor.source_key(),
    ]);
    assert_eq!(hash_keys.len(), 3);
    assert_eq!(tree_keys.len(), 3);
    assert_eq!(
        format!("{:?}", route_a.source_key()),
        "NetworkReplySourceKey(..)",
        "debug output must not reveal actor or connection internals"
    );
}

#[test]
fn reply_route_source_updates_are_ordinal_monotonic_and_target_scoped() {
    let owner = Arc::new(());
    let other_owner = Arc::new(());
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let other_target = PeerId::from(KeyPair::random().public_key().clone());
    let prior = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(&owner, delivery_peer.clone(), 30, 10),
        10,
    );
    let reconnect = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(&owner, delivery_peer.clone(), 31, 11),
        11,
    );
    let delayed_prior_delivery =
        NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&prior.tenure), 13);
    let equal_connection_ordinal_different_tenure = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(&owner, delivery_peer.clone(), 36, 11),
        14,
    );
    let equal_but_distinct = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(&owner, delivery_peer.clone(), 32, 12),
        10,
    );
    let retargeted = NetworkReplyRoute::new(
        other_target,
        test_reply_tenure(&owner, delivery_peer.clone(), 33, 12),
        12,
    );
    let different_source = NetworkReplyRoute::new(
        prior.semantic_target.clone(),
        test_reply_tenure(
            &owner,
            PeerId::from(KeyPair::random().public_key().clone()),
            34,
            12,
        ),
        12,
    );
    let foreign = NetworkReplyRoute::new(
        semantic_target,
        test_reply_tenure(&other_owner, delivery_peer, 35, 12),
        12,
    );

    assert_eq!(
        prior.clone().source_update_from(&prior),
        Ok(NetworkReplyRouteSourceUpdate::Exact)
    );
    assert!(prior.same_tenure(&prior.clone()));
    assert!(!reconnect.same_tenure(&prior));
    assert_eq!(
        reconnect.source_update_from(&prior),
        Ok(NetworkReplyRouteSourceUpdate::Reconnected)
    );
    assert_eq!(
        prior.source_update_from(&reconnect),
        Err(NetworkReplyRouteError::Stale)
    );
    assert_eq!(
        delayed_prior_delivery.source_update_from(&reconnect),
        Err(NetworkReplyRouteError::Stale),
        "a larger delivery ordinal cannot roll connection tenure backward"
    );
    assert_eq!(
        reconnect.source_update_from(&delayed_prior_delivery),
        Err(NetworkReplyRouteError::Stale),
        "reconnect freshness requires both actor-global ordinals to advance"
    );
    assert_eq!(
        equal_connection_ordinal_different_tenure.source_update_from(&reconnect),
        Err(NetworkReplyRouteError::EqualConnectionOrdinalDifferentTenure),
        "one actor-global connection ordinal cannot name two tenures"
    );
    assert_eq!(
        equal_but_distinct.source_update_from(&prior),
        Err(NetworkReplyRouteError::EqualOrdinalDifferentTenure)
    );
    assert_eq!(
        retargeted.source_update_from(&prior),
        Err(NetworkReplyRouteError::Retargeted)
    );
    assert_eq!(
        different_source.source_update_from(&prior),
        Err(NetworkReplyRouteError::DifferentSource)
    );
    assert_eq!(
        foreign.source_update_from(&prior),
        Err(NetworkReplyRouteError::ForeignOwner)
    );

    reconnect.tenure.cancel();
    assert_eq!(
        reconnect.source_update_from(&prior),
        Err(NetworkReplyRouteError::Inactive)
    );
}

#[test]
fn dependent_test_fixture_mints_opaque_tenures_and_delivery_ordinals() {
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let other_target = PeerId::from(KeyPair::random().public_key().clone());
    let mut fixture = NetworkReplyRouteTestFixture::new(delivery_peer);
    let prior = fixture.mint(semantic_target.clone());
    let exact_clone = prior.clone();
    let later = fixture
        .redeliver(&prior)
        .expect("mint a later delivery on the same tenure");
    let reconnected = fixture.mint(semantic_target);
    let retargeted = fixture.mint(other_target);

    assert!(prior.is_active());
    assert_eq!(
        prior.process_local_identity_hash(),
        exact_clone.process_local_identity_hash(),
        "an exact clone retains the immutable delivery identity"
    );
    assert_ne!(
        prior.process_local_identity_hash(),
        later.process_local_identity_hash(),
        "a same-tenure redelivery receives another actor-global ordinal"
    );
    assert_ne!(
        later.process_local_identity_hash(),
        reconnected.process_local_identity_hash(),
        "a reconnect receives another immutable delivery identity"
    );
    let prior_identity = prior.process_local_identity_hash();
    assert_eq!(
        reconnected.source_update_from(&prior),
        Ok(NetworkReplyRouteSourceUpdate::Reconnected)
    );
    assert_eq!(reconnected.source_key(), prior.source_key());
    assert_eq!(
        reconnected.source_key().process_local_identity_hash(),
        prior.source_key().process_local_identity_hash(),
        "a reconnect under one actor owner preserves the source projection"
    );
    assert_eq!(
        retargeted.source_update_from(&reconnected),
        Err(NetworkReplyRouteError::Retargeted)
    );
    assert!(fixture.mark_reply_unwritable_while_delivery_active(&prior));
    assert!(prior.is_active());
    assert!(
        !prior.is_reply_writable(),
        "draining test fixture preserves delivery authority but closes its writer"
    );
    assert!(fixture.retire(&prior));
    assert!(!prior.is_active());
    assert_eq!(
        prior.process_local_identity_hash(),
        prior_identity,
        "retirement cannot rewrite immutable delivery identity"
    );

    let foreign_delivery = PeerId::from(KeyPair::random().public_key().clone());
    let mut foreign_fixture = NetworkReplyRouteTestFixture::new(foreign_delivery);
    let foreign = foreign_fixture.mint(reconnected.semantic_target().clone());
    assert!(!fixture.mark_reply_unwritable_while_delivery_active(&foreign));
    assert!(!fixture.retire(&foreign));
    assert!(foreign.is_active());
    let mut same_peer_foreign_fixture =
        NetworkReplyRouteTestFixture::new(prior.authenticated_via().clone());
    let same_peer_foreign = same_peer_foreign_fixture.mint(prior.semantic_target().clone());
    assert_ne!(
        prior.source_key(),
        same_peer_foreign.source_key(),
        "two actor owners must not alias even for the same authenticated peer"
    );
    assert_ne!(
        prior.source_key().process_local_identity_hash(),
        same_peer_foreign.source_key().process_local_identity_hash(),
        "the fixed-width source projection must retain opaque actor ownership"
    );
}

#[test]
fn cancelled_newer_hub_cannot_erase_older_independent_route_attempt() {
    let owner = Arc::new(());
    let older_hub = PeerId::from(KeyPair::random().public_key().clone());
    let newer_hub = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let older = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(&owner, older_hub, 40, 20),
        20,
    );
    let newer = NetworkReplyRoute::new(
        semantic_target,
        test_reply_tenure(&owner, newer_hub, 41, 21),
        21,
    );

    assert_ne!(older.source_key(), newer.source_key());
    let mut routes = NetworkReplyRoutes::try_from_route(older.clone()).expect("older route");
    routes
        .merge(&NetworkReplyRoutes::try_from_route(newer.clone()).expect("newer route"))
        .expect("alternate hub owns an independent attempt");
    assert_eq!(routes.len(), 2);
    newer.tenure.cancel();
    assert!(routes.iter().any(|route| route.same_delivery(&older)));
    assert!(older.is_active());
}

#[test]
fn dependent_fixture_models_bounded_actor_global_multi_hub_ownership() {
    let older_hub = PeerId::from(KeyPair::random().public_key().clone());
    let newer_hub = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let mut fixture = NetworkReplyRouteTestFixture::new(older_hub.clone());
    let older = fixture.mint_via(semantic_target.clone(), older_hub);
    let newer = fixture.mint_via(semantic_target, newer_hub);

    let mut set = NetworkReplyRoutes::try_from_route(older.clone()).expect("older route");
    set.merge(&NetworkReplyRoutes::try_from_route(newer.clone()).expect("newer route"))
        .expect("alternate hub route");
    assert_eq!(set.len(), 2);
    assert!(fixture.retire(&newer));
    assert!(set.iter().any(|route| route.same_delivery(&older)));
    assert!(older.is_active());
}

#[test]
fn reply_route_pruning_retains_equal_ordinal_tenure_tombstone() {
    let hub = PeerId::from(KeyPair::random().public_key().clone());
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(hub.clone(), 2);
    let retired = fixture.mint_via(target.clone(), hub.clone());
    let mut routes =
        NetworkReplyRoutes::try_from_route(retired.clone()).expect("initial live route");
    let before_pruning = routes.clone();
    let mut forged_live_omission = before_pruning.clone();
    assert!(forged_live_omission.remove_completed_source(&retired.source_key()));
    let mut no_op_snapshot = before_pruning.clone();
    let (retained_count, no_op_receipt) = no_op_snapshot.retain_active_with_receipt();
    assert_eq!(retained_count, 1);
    assert!(
        no_op_receipt.into_output(&forged_live_omission).is_none(),
        "a receipt cannot be consumed against a caller-invented input omission"
    );
    let mut no_op_snapshot = before_pruning.clone();
    let (_, no_op_receipt) = no_op_snapshot.retain_active_with_receipt();
    let exact_no_op = no_op_receipt
        .into_output(&before_pruning)
        .expect("the receipt returns its operation-owned no-op output");
    assert!(
        exact_no_op.has_same_exact_history(&before_pruning),
        "the no-op snapshot retains every exact live delivery"
    );

    let (retained_count, prune_receipt) =
        routes.retain_active_with_receipt_after_snapshot(|| assert!(fixture.retire(&retired)));
    assert_eq!(
        retained_count, 1,
        "a route retiring after the snapshot must remain for the next bounded pass"
    );
    routes = prune_receipt
        .into_output(&before_pruning)
        .expect("consume the exact first-snapshot receipt");
    assert!(!retired.is_active());
    assert!(routes.iter().any(|route| route.same_delivery(&retired)));
    assert!(
        routes.retired_attempts.is_empty(),
        "the first pass must neither remove nor tombstone an unsnapshotted retirement"
    );
    let before_second_pruning = routes.clone();
    let (retained_count, prune_receipt) = routes.retain_active_with_receipt();
    assert_eq!(retained_count, 0);
    routes = prune_receipt
        .into_output(&before_second_pruning)
        .expect("consume the exact second-snapshot receipt");
    assert!(
        routes
            .retired_attempts
            .get(&retired.source_key())
            .is_some_and(|route| route.same_delivery(&retired)),
        "the next pass must remove and tombstone the exact retired delivery"
    );
    let collision = fixture
        .forge_equal_ordinal_different_tenure(&retired, target.clone(), hub.clone())
        .expect("forge an active capability with the retired delivery ordinal");
    assert!(matches!(
        NetworkReplyRoutes::try_from_route(collision),
        Err(NetworkReplyRouteError::EqualOrdinalDifferentTenure)
    ));
    assert!(routes.is_empty());

    let reconnected = fixture.mint_via(target, hub);
    routes
        .merge(
            &NetworkReplyRoutes::try_from_route(reconnected.clone())
                .expect("later reconnect route"),
        )
        .expect("a genuinely later delivery remains admissible");
    assert!(routes.iter().any(|route| route.same_delivery(&reconnected)));
}

#[test]
fn delayed_superseded_tenure_cannot_replace_or_tombstone_newer_same_source_writer() {
    let hub = PeerId::from(KeyPair::random().public_key().clone());
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(hub.clone(), 1);
    let old_route = fixture.mint_via(target.clone(), hub.clone());
    let current_route = fixture.mint_via(target.clone(), hub);
    let delayed_old_route = fixture
        .redeliver(&old_route)
        .expect("old tenure can deliver after the replacement was observed");
    assert!(delayed_old_route.delivery_ordinal > current_route.delivery_ordinal);
    assert!(delayed_old_route.tenure.connection_ordinal < current_route.tenure.connection_ordinal);

    let current = NetworkReplyRoutes::try_from_route(current_route.clone())
        .expect("current writer route set");
    let delayed = NetworkReplyRoutes::try_from_route(delayed_old_route.clone())
        .expect("delayed old-tenure observation");

    let mut strict_live = current.clone();
    assert_eq!(
        strict_live.merge(&delayed),
        Err(NetworkReplyRouteError::Stale),
        "strict attachment rejects a superseded tenure even at a larger delivery ordinal"
    );
    assert!(
        strict_live
            .iter()
            .any(|route| route.same_delivery(&current_route))
    );

    let mut observed_live = current.clone();
    observed_live
        .merge_observed(&delayed)
        .expect("observed stale delivery is a source-local no-op");
    assert!(observed_live.has_same_exact_history(&current));

    assert!(fixture.retire(&old_route));
    let mut delayed_tombstone = delayed;
    assert_eq!(delayed_tombstone.retain_active(), 0);
    assert!(
        delayed_tombstone
            .retired_attempts
            .get(&delayed_old_route.source_key())
            .is_some_and(|route| route.same_delivery(&delayed_old_route))
    );

    let mut strict_tombstone = current.clone();
    strict_tombstone
        .merge(&delayed_tombstone)
        .expect("a stale tombstone preserves collision history without retiring the writer");
    assert!(
        strict_tombstone
            .iter()
            .any(|route| route.same_delivery(&current_route)),
        "a lower-tenure tombstone must not erase the responsive replacement writer"
    );
    assert!(strict_tombstone.has_valid_container_shape());

    let mut observed_tombstone = current;
    observed_tombstone
        .merge_observed(&delayed_tombstone)
        .expect("observed tombstone uses the same joint tenure/delivery ordering");
    assert!(
        observed_tombstone
            .iter()
            .any(|route| route.same_delivery(&current_route))
    );
    assert!(observed_tombstone.has_valid_container_shape());
    assert!(strict_tombstone.has_same_exact_history(&observed_tombstone));
}

#[test]
fn reply_route_binding_rejects_evicted_tombstone_collision() {
    let hub_a = PeerId::from(KeyPair::random().public_key().clone());
    let hub_b = PeerId::from(KeyPair::random().public_key().clone());
    let hub_c = PeerId::from(KeyPair::random().public_key().clone());
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), 2);
    let route_a = fixture.mint_via(target.clone(), hub_a.clone());
    let source_a = route_a.source_key();
    let mut history = NetworkReplyRoutes::try_from_route(route_a.clone()).expect("source A route");

    assert!(fixture.retire(&route_a));
    assert_eq!(history.retain_active(), 0);
    let route_b = fixture.mint_via(target.clone(), hub_b);
    history
        .merge(&NetworkReplyRoutes::try_from_route(route_b.clone()).expect("source B route"))
        .expect("source B follows retired source A");
    assert!(fixture.retire(&route_b));
    assert_eq!(history.retain_active(), 0);
    let route_c = fixture.mint_via(target.clone(), hub_c);
    history
        .merge(&NetworkReplyRoutes::try_from_route(route_c.clone()).expect("source C route"))
        .expect("source C follows retired source B");
    assert!(fixture.retire(&route_c));
    assert_eq!(history.retain_active(), 0);
    assert_eq!(history.retired_attempts.len(), 2);
    assert!(
        !history.retired_attempts.contains_key(&source_a),
        "capacity-two A/B/C churn must evict the oldest source-A tombstone"
    );

    let collision = fixture
        .forge_equal_ordinal_different_tenure(&route_a, target, hub_a)
        .expect("forge tenure substitution after source-A history eviction");
    assert!(route_a.equal_ordinal_different_tenure(&collision));
    assert!(!collision.is_active());
    assert!(matches!(
        NetworkReplyRoutes::try_from_route(collision.clone()),
        Err(NetworkReplyRouteError::EqualOrdinalDifferentTenure)
    ));

    let collision_source = collision.source_key();
    let unchecked_candidate = NetworkReplyRoutes {
        semantic_target: history.semantic_target.clone(),
        owner: Arc::clone(&history.owner),
        source_capacity: history.source_capacity,
        attempts: BTreeMap::from([(collision_source, collision)]),
        retired_attempts: BTreeMap::new(),
    };
    assert!(matches!(
        history.merge(&unchecked_candidate),
        Err(NetworkReplyRouteError::EqualOrdinalDifferentTenure)
    ));
    assert!(history.is_empty());
}

#[test]
fn reply_route_set_isolates_sources_preserves_cursors_and_prunes_retired_capacity() {
    let hub_a = PeerId::from(KeyPair::random().public_key().clone());
    let hub_b = PeerId::from(KeyPair::random().public_key().clone());
    let hub_c = PeerId::from(KeyPair::random().public_key().clone());
    let target = PeerId::from(KeyPair::random().public_key().clone());
    let mut fixture = NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), 2);
    let route_a = fixture.mint_via(target.clone(), hub_a.clone());
    let route_b = fixture.mint_via(target.clone(), hub_b.clone());
    let route_c = fixture.mint_via(target.clone(), hub_c);
    let mut routes =
        NetworkReplyRoutes::try_from_route(route_a.clone()).expect("first source route");

    routes
        .merge(&NetworkReplyRoutes::try_from_route(route_a.clone()).expect("exact duplicate"))
        .expect("an exact duplicate must not consume another source slot");
    assert_eq!(routes.len(), 1);

    let later_a = fixture
        .redeliver(&route_a)
        .expect("same-tenure later delivery");
    routes
        .merge(&NetworkReplyRoutes::try_from_route(later_a.clone()).expect("later A"))
        .expect("later delivery updates only source A");
    assert_eq!(routes.len(), 1);
    assert!(routes.iter().any(|route| route.same_delivery(&later_a)));
    assert!(matches!(
        routes
            .merge(&NetworkReplyRoutes::try_from_route(route_a.clone()).expect("stale live route")),
        Err(NetworkReplyRouteError::Stale)
    ));

    assert!(fixture.retire(&route_a));
    let equal_ordinal_different_tenure = fixture
        .forge_equal_ordinal_different_tenure(&later_a, target.clone(), hub_a.clone())
        .expect("adversarial fixture reuses an opaque delivery ordinal");
    assert!(later_a.equal_ordinal_different_tenure(&equal_ordinal_different_tenure));
    assert!(matches!(
        NetworkReplyRoutes::try_from_route(equal_ordinal_different_tenure.clone()),
        Err(NetworkReplyRouteError::EqualOrdinalDifferentTenure)
    ));
    assert_eq!(routes.len(), 1);
    assert!(routes.iter().any(|route| route.same_delivery(&later_a)));

    let reconnected_a = fixture.mint_via(target.clone(), hub_a);
    routes
        .merge(
            &NetworkReplyRoutes::try_from_route(reconnected_a.clone())
                .expect("reconnected source A"),
        )
        .expect("a reconnect updates only its authenticated source");
    assert_eq!(routes.len(), 1);
    assert!(
        routes
            .iter()
            .any(|route| route.same_delivery(&reconnected_a))
    );

    routes
        .merge(&NetworkReplyRoutes::try_from_route(route_b.clone()).expect("source B"))
        .expect("alternate source starts an independent attempt");
    assert_eq!(routes.len(), 2);
    assert!(matches!(
        routes.merge(&NetworkReplyRoutes::try_from_route(route_c.clone()).expect("source C")),
        Err(NetworkReplyRouteError::Capacity)
    ));

    assert!(fixture.retire(&route_b));
    assert_eq!(
        routes.retain_active(),
        1,
        "owned maintenance prunes only the retired source tenure"
    );
    routes
        .merge(&NetworkReplyRoutes::try_from_route(route_c.clone()).expect("source C"))
        .expect("retired source capacity is released before adding C");
    assert_eq!(routes.len(), 2);
    assert!(
        routes
            .iter()
            .any(|route| route.same_delivery(&reconnected_a))
    );
    assert!(routes.iter().any(|route| route.same_delivery(&route_c)));

    let later_reconnected_a = fixture
        .redeliver(&reconnected_a)
        .expect("same-tenure source A redelivery");
    let foreign_hub = PeerId::from(KeyPair::random().public_key().clone());
    let mut foreign_fixture = NetworkReplyRouteTestFixture::new(foreign_hub);
    let foreign = foreign_fixture.mint(target.clone());
    let mut invalid = NetworkReplyRoutes::try_from_route(later_reconnected_a.clone())
        .expect("valid member of adversarial candidate");
    assert!(
        invalid
            .attempts
            .insert(foreign.source_key(), foreign.clone())
            .is_none()
    );
    assert!(matches!(
        routes.merge(&invalid),
        Err(NetworkReplyRouteError::ForeignOwner)
    ));
    assert_eq!(routes.len(), 2);
    assert!(
        routes
            .iter()
            .any(|route| route.same_delivery(&reconnected_a))
    );
    assert!(routes.iter().any(|route| route.same_delivery(&route_c)));
    assert!(
        !routes
            .iter()
            .any(|route| route.same_delivery(&later_reconnected_a)),
        "an invalid multi-member merge must be atomic"
    );

    routes
        .merge(
            &NetworkReplyRoutes::try_from_route(later_reconnected_a.clone())
                .expect("later source A delivery"),
        )
        .expect("install later source A before observed-history merge");
    assert!(fixture.retire(&route_c));
    assert_eq!(routes.retain_active(), 1);
    let fresh_b = fixture.mint_via(target.clone(), hub_b);
    let mut mixed_observation = NetworkReplyRoutes::try_from_route(reconnected_a.clone())
        .expect("stale source A observation remains independently live");
    assert!(
        mixed_observation
            .attempts
            .insert(fresh_b.source_key(), fresh_b.clone())
            .is_none()
    );
    assert!(
        mixed_observation
            .retired_attempts
            .insert(route_a.source_key(), route_a.clone())
            .is_none()
    );
    routes
        .merge_observed(&mixed_observation)
        .expect("stale or inactive A history must not poison fresh sibling B");
    assert_eq!(routes.len(), 2);
    assert!(
        routes
            .iter()
            .any(|route| route.same_delivery(&later_reconnected_a))
    );
    assert!(routes.iter().any(|route| route.same_delivery(&fresh_b)));
    assert!(
        !routes
            .iter()
            .any(|route| route.same_delivery(&reconnected_a)),
        "observed merging must not roll source A back"
    );

    let capacity_route = fixture.mint_via(
        target.clone(),
        PeerId::from(KeyPair::random().public_key().clone()),
    );
    assert!(matches!(
        routes.merge_observed(
            &NetworkReplyRoutes::try_from_route(capacity_route.clone())
                .expect("third observed source")
        ),
        Err(NetworkReplyRouteError::Capacity)
    ));
    assert!(
        !routes
            .iter()
            .any(|route| route.same_delivery(&capacity_route)),
        "observed capacity failure must be atomic"
    );

    let newer_a = fixture
        .redeliver(&later_reconnected_a)
        .expect("newer source A delivery");
    let mut foreign_observation = NetworkReplyRoutes::try_from_route(newer_a.clone())
        .expect("valid member before foreign observed member");
    assert!(
        foreign_observation
            .attempts
            .insert(foreign.source_key(), foreign)
            .is_none()
    );
    assert!(matches!(
        routes.merge_observed(&foreign_observation),
        Err(NetworkReplyRouteError::ForeignOwner)
    ));
    assert!(
        !routes.iter().any(|route| route.same_delivery(&newer_a)),
        "foreign observed member must reject every sibling atomically"
    );

    let collision = fixture
        .forge_equal_ordinal_different_tenure(
            &later_reconnected_a,
            target,
            reconnected_a.authenticated_via().clone(),
        )
        .expect("forge inactive collision for observed-history preflight");
    collision.tenure.cancel();
    let later_b = fixture
        .redeliver(&fresh_b)
        .expect("later source B delivery");
    let mut collision_observation = NetworkReplyRoutes::try_from_route(later_b.clone())
        .expect("valid member before inactive collision tombstone");
    assert!(
        collision_observation
            .retired_attempts
            .insert(collision.source_key(), collision)
            .is_none()
    );
    assert!(matches!(
        routes.merge_observed(&collision_observation),
        Err(NetworkReplyRouteError::EqualOrdinalDifferentTenure)
    ));
    assert!(
        !routes.iter().any(|route| route.same_delivery(&later_b)),
        "inactive collision history must reject every sibling atomically"
    );

    let retired_newer_b = fixture
        .redeliver(&fresh_b)
        .expect("newer source B observation later retires live B");
    let mut retirement_observation =
        NetworkReplyRoutes::try_from_route(later_reconnected_a.clone())
            .expect("source A keeps the observed set nonempty");
    assert!(
        retirement_observation
            .attempts
            .insert(capacity_route.source_key(), capacity_route.clone())
            .is_none()
    );
    assert!(
        retirement_observation
            .retired_attempts
            .insert(retired_newer_b.source_key(), retired_newer_b)
            .is_none()
    );
    let mut strict_reconciliation = routes.clone();
    strict_reconciliation
        .merge(&retirement_observation)
        .expect("strict history merge must release tombstone capacity first");
    assert!(
        strict_reconciliation
            .iter()
            .any(|route| route.same_delivery(&capacity_route))
    );
    assert!(
        !strict_reconciliation
            .iter()
            .any(|route| route.same_delivery(&fresh_b))
    );
    routes
        .merge_observed(&retirement_observation)
        .expect("tombstone capacity release must precede a fresh sibling");
    assert_eq!(routes.len(), 2);
    assert!(
        routes
            .iter()
            .any(|route| route.same_delivery(&later_reconnected_a))
    );
    assert!(
        !routes.iter().any(|route| route.same_delivery(&fresh_b)),
        "a later retired observation must prevent dispatch on stale live B"
    );
    assert!(
        routes
            .iter()
            .any(|route| route.same_delivery(&capacity_route)),
        "fresh sibling must consume capacity released by the tombstone"
    );
}

#[test]
fn route_cancelled_between_preflight_and_admission_retires_without_queue_ownership() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer, 35, 13);
    let route = NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure), 13);
    assert!(
        route.is_active(),
        "preflight observes the live request tenure"
    );

    tenure.cancel();
    assert!(matches!(
        handle.post_reply_recoverable(
            Post {
                data: DeferredProgressMsg::Lane(7),
                peer_id: semantic_target,
                priority: Priority::High,
            },
            &route,
            None,
        ),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InactiveReplyRoute,
            ..
        })
    ));
    assert!(
        progress_rx.try_recv().is_err(),
        "the canceled occurrence must not consume actor queue or byte ownership"
    );
}

#[test]
fn reply_actor_admission_does_not_complete_writer_flush_ack() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer, 36, 14);
    let route = NetworkReplyRoute::new(semantic_target.clone(), tenure, 14);

    let mut completion = handle
        .post_reply_recoverable_with_flush_ack(
            Post {
                data: DeferredProgressMsg::Lane(8),
                peer_id: semantic_target,
                priority: Priority::High,
            },
            &route,
            None,
        )
        .expect("live reply route admits one actor item")
        .expect("new actor admission returns one completion");
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Pending);

    let admitted = progress_rx
        .try_recv()
        .expect("reply crossed actor admission");
    assert_eq!(
        completion.poll(),
        NetworkReplyFlushAckStatus::Pending,
        "actor admission is not peer-writer completion"
    );
    drop(admitted);
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Closed);
    assert_eq!(
        completion.poll(),
        NetworkReplyFlushAckStatus::Closed,
        "closed completion is terminal"
    );
}

#[test]
fn reply_timeout_attempt_is_retained_by_actor_admission_ticket() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer, 45, 25);
    let route = NetworkReplyRoute::new(semantic_target.clone(), tenure, 25);
    let post = |marker| Post {
        data: DeferredProgressMsg::Lane(marker),
        peer_id: semantic_target.clone(),
        priority: Priority::High,
    };

    let _first_completion = handle
        .post_reply_recoverable_with_flush_ack_at_attempt(post(90), &route, None, 0)
        .expect("first reply occupies the source lane")
        .expect("first reply owns one completion");
    let first_actor_item = progress_rx.try_recv().expect("first reply actor item");
    let (second, second_ticket) =
        match handle.post_reply_recoverable_with_flush_ack_at_attempt(post(91), &route, None, 2) {
            Err(NetworkActorAdmissionError::Backpressured {
                message,
                ticket: Some(ticket),
                rank: 1,
            }) => (message, ticket),
            other => panic!("second reply must retain its adaptive-attempt ticket: {other:?}"),
        };
    drop(first_actor_item);

    let second_completion = handle
        .post_reply_recoverable_with_flush_ack_at_attempt(second, &route, Some(second_ticket), 2)
        .expect("the unchanged adaptive attempt keeps its actor ticket")
        .expect("the retried reply owns one completion");
    assert_eq!(
        second_completion.identity().reply_writer_timeout_attempt(),
        2,
        "actor admission must retain the requested timeout generation in its completion identity"
    );
    let second_actor_item = progress_rx.try_recv().expect("second reply actor item");

    let (third, third_ticket) =
        match handle.post_reply_recoverable_with_flush_ack_at_attempt(post(92), &route, None, 4) {
            Err(NetworkActorAdmissionError::Backpressured {
                message,
                ticket: Some(ticket),
                rank: 1,
            }) => (message, ticket),
            other => panic!("third reply must retain its adaptive-attempt ticket: {other:?}"),
        };
    assert!(matches!(
        handle.post_reply_recoverable_with_flush_ack_at_attempt(
            third,
            &route,
            Some(third_ticket),
            5,
        ),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));
    drop(second_actor_item);
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[test]
fn reply_flush_identity_binds_ticket_tenure_source_payload_and_delivery_occurrence() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let authenticated_source_a = PeerId::from(KeyPair::random().public_key().clone());
    let authenticated_source_b = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure_a = test_reply_tenure(
        &handle.reply_route_owner,
        authenticated_source_a.clone(),
        51,
        31,
    );
    let first_route = NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure_a), 70);
    let later_route = NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure_a), 71);
    let reconnected_route = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(
            &handle.reply_route_owner,
            authenticated_source_a.clone(),
            52,
            32,
        ),
        72,
    );
    let other_source_route = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(
            &handle.reply_route_owner,
            authenticated_source_b.clone(),
            53,
            33,
        ),
        73,
    );
    let first = handle
        .post_reply_recoverable_with_flush_ack(
            Post {
                data: DeferredProgressMsg::Lane(80),
                peer_id: semantic_target.clone(),
                priority: Priority::Low,
            },
            &first_route,
            None,
        )
        .expect("first reply identity fixture must cross actor admission")
        .expect("first reply occurrence must mint one flush identity");
    let first_actor_item = progress_rx
        .try_recv()
        .expect("first identity fixture must retain the admitted actor item");
    let (later_post, later_ticket) = match handle.post_reply_recoverable_with_flush_ack(
        Post {
            data: DeferredProgressMsg::Lane(80),
            peer_id: semantic_target.clone(),
            priority: Priority::Low,
        },
        &first_route,
        None,
    ) {
        Err(NetworkActorAdmissionError::Backpressured {
            message,
            ticket: Some(ticket),
            rank: 1,
        }) => (message, ticket),
        other => panic!("same-source reply must retain its rank-one ticket: {other:?}"),
    };
    drop(first_actor_item);
    let later = handle
        .post_reply_recoverable_with_flush_ack(later_post, &later_route, Some(later_ticket))
        .expect("same-tenure later delivery must retain the exact admission ticket")
        .expect("later delivery must mint one distinct flush occurrence");
    drop(
        progress_rx
            .try_recv()
            .expect("later delivery must retain the admitted actor item"),
    );

    let mut admit = |route: &NetworkReplyRoute, marker: u8| {
        let completion = handle
            .post_reply_recoverable_with_flush_ack(
                Post {
                    data: DeferredProgressMsg::Lane(marker),
                    peer_id: semantic_target.clone(),
                    priority: Priority::Low,
                },
                route,
                None,
            )
            .expect("live reply identity fixture must cross actor admission")
            .expect("a fresh reply occurrence must mint one flush identity");
        drop(
            progress_rx
                .try_recv()
                .expect("identity fixture must retain the admitted actor item"),
        );
        completion
    };

    let reconnected = admit(&reconnected_route, 80);
    let other_source = admit(&other_source_route, 80);
    let other_payload = admit(
        &NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure_a), 74),
        81,
    );
    let first_identity = first.identity();
    let later_identity = later.identity();

    assert_eq!(first_identity.semantic_target(), &semantic_target);
    assert_eq!(
        first_identity.authenticated_source_peer(),
        &authenticated_source_a
    );
    assert!(first_identity.is_authenticated_via(&authenticated_source_a));
    assert_eq!(first_identity.connection_tenure_ordinal(), 31);
    assert_eq!(first_identity.delivery_ordinal(), 70);
    assert_eq!(later_identity.delivery_ordinal(), 71);
    assert_eq!(first_identity.ticket_rank(), 1);
    assert_eq!(first_identity.ticket_topic(), message::Topic::Consensus);
    assert!(first_identity.ticket_stream_wire_bytes() > 0);
    assert!(first_identity.is_bound_to_tenure(&first_route));
    assert!(first_identity.is_bound_to_delivery(&first_route));
    assert!(first_identity.is_bound_to_tenure(&later_route));
    assert!(!first_identity.is_bound_to_delivery(&later_route));
    assert!(!first_identity.is_bound_to_tenure(&reconnected_route));
    assert!(!first_identity.is_bound_to_tenure(&other_source_route));
    assert!(first_identity.is_bound_to_canonical_reply(&Post {
        data: DeferredProgressMsg::Lane(80),
        peer_id: semantic_target.clone(),
        priority: Priority::Low,
    }));
    assert!(!first_identity.is_bound_to_canonical_reply(&Post {
        data: DeferredProgressMsg::Lane(81),
        peer_id: semantic_target.clone(),
        priority: Priority::Low,
    }));

    assert_eq!(first_identity.ticket_id(), later_identity.ticket_id());
    assert_eq!(
        first_identity.canonical_request_digest(),
        later_identity.canonical_request_digest()
    );
    assert!(first_identity.same_ticket_identity(later_identity));
    assert!(later_identity.same_ticket_identity(first_identity));
    assert!(!first_identity.same_delivery_occurrence(later_identity));
    assert_eq!(first_identity.source_key(), later_identity.source_key());
    assert_eq!(
        first_identity.source_key().process_local_identity_hash(),
        later_identity.source_key().process_local_identity_hash(),
        "later deliveries retain one opaque authenticated-source owner"
    );
    assert_ne!(
        first_identity.process_local_route_identity_hash(),
        later_identity.process_local_route_identity_hash(),
        "later deliveries must retain distinct exact-route identities"
    );
    assert_eq!(
        first_identity.source_key(),
        reconnected.identity().source_key(),
        "a reconnect keeps source fairness identity while changing ticket tenure"
    );
    assert_eq!(
        first_identity.source_key().process_local_identity_hash(),
        reconnected
            .identity()
            .source_key()
            .process_local_identity_hash(),
        "a reconnect preserves the process-local source projection"
    );
    assert_ne!(
        first_identity.process_local_route_identity_hash(),
        reconnected.identity().process_local_route_identity_hash(),
        "a reconnect replaces the exact admitted route projection"
    );
    assert!(!first_identity.same_ticket_identity(reconnected.identity()));
    assert!(!first_identity.same_ticket_identity(other_source.identity()));
    assert!(!first_identity.same_ticket_identity(other_payload.identity()));

    let mut foreign_budget_only = first_identity.clone();
    foreign_budget_only.ticket.budget = NetworkActorProgressBudget::new(1, 1, 1)
        .expect("foreign identity budget geometry must be valid");
    assert!(foreign_budget_only.is_bound_to_delivery(&first_route));
    assert_eq!(first_identity.ticket_id(), foreign_budget_only.ticket_id());
    assert_eq!(
        first_identity.canonical_request_digest(),
        foreign_budget_only.canonical_request_digest()
    );
    assert!(
        !first_identity.same_ticket_identity(&foreign_budget_only),
        "equal ticket facts under another opaque budget owner must not alias"
    );
    assert_ne!(
        first_identity.process_local_writer_occurrence_identity_hash(),
        foreign_budget_only.process_local_writer_occurrence_identity_hash(),
        "the writer occurrence must retain the opaque ticket-budget owner"
    );

    let (
        foreign_handle,
        _foreign_safety_rx,
        mut foreign_progress_rx,
        _foreign_high_rx,
        _foreign_low_rx,
    ) = handle_with_network_receivers::<DeferredProgressMsg>();
    let foreign_route = NetworkReplyRoute::new(
        semantic_target.clone(),
        test_reply_tenure(
            &foreign_handle.reply_route_owner,
            authenticated_source_a,
            51,
            31,
        ),
        70,
    );
    let foreign = foreign_handle
        .post_reply_recoverable_with_flush_ack(
            Post {
                data: DeferredProgressMsg::Lane(80),
                peer_id: semantic_target,
                priority: Priority::Low,
            },
            &foreign_route,
            None,
        )
        .expect("foreign actor admits its own exact reply")
        .expect("foreign actor mints its own flush identity");
    drop(
        foreign_progress_rx
            .try_recv()
            .expect("foreign actor retains its admitted reply"),
    );
    assert_eq!(first_identity.ticket_id(), foreign.identity().ticket_id());
    assert_eq!(
        first_identity.ticket_topic(),
        foreign.identity().ticket_topic()
    );
    assert_eq!(
        first_identity.ticket_stream_wire_bytes(),
        foreign.identity().ticket_stream_wire_bytes()
    );
    assert_eq!(
        first_identity.canonical_request_digest(),
        foreign.identity().canonical_request_digest()
    );
    assert!(!first_identity.same_ticket_identity(foreign.identity()));
    assert!(!first_identity.same_delivery_occurrence(foreign.identity()));
    assert_ne!(first_identity.source_key(), foreign.identity().source_key());
    assert_ne!(
        first_identity.source_key().process_local_identity_hash(),
        foreign
            .identity()
            .source_key()
            .process_local_identity_hash(),
        "the source projection must reject the same peer under another actor owner"
    );
    assert_ne!(
        first_identity.process_local_route_identity_hash(),
        foreign.identity().process_local_route_identity_hash(),
        "the exact route projection must reject another actor owner"
    );

    let cloned_first_identity = first_identity.clone();
    let rebuilt_first_identity =
        NetworkReplyFlushIdentity::from_admitted_ticket(first_identity.ticket.clone())
            .expect("the same admitted ticket can reproduce only its field projection");
    assert!(
        first_identity.same_delivery_occurrence(&rebuilt_first_identity),
        "ticket and delivery fields alone intentionally ignore completion-claim identity"
    );
    assert!(first_identity.same_writer_flush_occurrence(&cloned_first_identity));
    assert!(
        !first_identity.same_writer_flush_occurrence(&rebuilt_first_identity),
        "an independently allocated claim is not the actor's exact writer completion"
    );
    assert_eq!(
        first_identity.process_local_route_identity_hash(),
        rebuilt_first_identity.process_local_route_identity_hash(),
        "rebuilding from the same ticket preserves only the route projection"
    );
    assert_eq!(
        first_identity.process_local_writer_occurrence_identity_hash(),
        cloned_first_identity.process_local_writer_occurrence_identity_hash(),
        "exact clones share one writer-occurrence projection"
    );
    assert_ne!(
        first_identity.process_local_writer_occurrence_identity_hash(),
        rebuilt_first_identity.process_local_writer_occurrence_identity_hash(),
        "an independently rebuilt completion must not alias the actor's claim"
    );
    assert!(first_identity.claim_writer_flush_once());
    assert!(
        !cloned_first_identity.claim_writer_flush_once(),
        "a cloned exact completion cannot mint a second writer-flush claim"
    );
}

#[test]
fn reply_flush_ack_cancellation_between_precheck_and_budget_lock_returns_none() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer, 38, 16);
    let route = NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure), 16);

    let completion = handle
        .post_reply_recoverable_with_flush_ack_inner(
            Post {
                data: DeferredProgressMsg::Lane(10),
                peer_id: semantic_target,
                priority: Priority::High,
            },
            &route,
            None,
            0,
            || tenure.cancel(),
        )
        .expect("a raced retirement preserves the existing no-op admission behavior");
    assert!(completion.is_none());
    assert!(!route.is_active());
    assert!(
        progress_rx.try_recv().is_err(),
        "cancelled occurrence transfers no actor item"
    );
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[test]
fn reply_wrapper_exposes_delivery_active_unwritable_no_ownership() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer, 39, 17);
    let route = NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure), 17);
    tenure.mark_draining();

    assert_eq!(
        handle
            .post_reply_recoverable(
                Post {
                    data: DeferredProgressMsg::Lane(11),
                    peer_id: semantic_target,
                    priority: Priority::High,
                },
                &route,
                None,
            )
            .expect("draining reply writer is an explicit no-ownership outcome"),
        NetworkReplyAdmissionOutcome::ReplyWriterUnavailable,
    );
    assert!(route.is_active());
    assert!(!route.is_reply_writable());
    assert!(progress_rx.try_recv().is_err());
    assert_eq!(handle.network_actor_progress_budget.retained(), 0);
}

#[test]
fn retired_reply_tenure_closes_flush_ack_without_false_completion() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer, 37, 15);
    let route = NetworkReplyRoute::new(semantic_target.clone(), Arc::clone(&tenure), 15);
    let mut completion = handle
        .post_reply_recoverable_with_flush_ack(
            Post {
                data: DeferredProgressMsg::Lane(9),
                peer_id: semantic_target,
                priority: Priority::High,
            },
            &route,
            None,
        )
        .expect("live reply route admits one actor item")
        .expect("new actor admission returns one completion");
    let admitted = progress_rx.try_recv().expect("reply actor item");
    let mut pending = ReliableActorPending::new(1);
    pending.push_back(admitted);

    tenure.cancel();
    assert_eq!(pending.release_cancelled_targets(), 1);
    assert_eq!(pending.len(), 0);
    assert_eq!(completion.poll(), NetworkReplyFlushAckStatus::Closed);
    assert_ne!(completion.poll(), NetworkReplyFlushAckStatus::Flushed);
}

#[test]
fn reply_flush_test_fixture_distinguishes_success_timeout_and_close() {
    let (mut flushed_control, mut flushed) = NetworkReplyFlushAckTestFixture::new();
    let flushed_identity = flushed.identity().clone();
    assert_eq!(flushed.poll(), NetworkReplyFlushAckStatus::Pending);
    assert!(flushed_control.flush());
    assert!(!flushed_control.flush());
    assert_eq!(flushed.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert_eq!(flushed.poll(), NetworkReplyFlushAckStatus::Flushed);
    assert!(
        flushed_identity.same_delivery_occurrence(flushed.identity()),
        "terminal polling must not mutate the immutable completion identity"
    );

    let (mut closed_control, mut closed) = NetworkReplyFlushAckTestFixture::new();
    let closed_identity = closed.identity().clone();
    assert_eq!(closed.poll(), NetworkReplyFlushAckStatus::Pending);
    assert!(closed_control.close());
    assert!(!closed_control.close());
    assert_eq!(closed.poll(), NetworkReplyFlushAckStatus::Closed);
    assert_eq!(closed.poll(), NetworkReplyFlushAckStatus::Closed);
    assert!(closed_identity.same_delivery_occurrence(closed.identity()));

    let (mut timeout_control, mut timed_out) = NetworkReplyFlushAckTestFixture::new();
    let timeout_identity = timed_out.identity().clone();
    assert_eq!(timed_out.poll(), NetworkReplyFlushAckStatus::Pending);
    assert!(timeout_control.timeout());
    assert!(!timeout_control.timeout());
    assert_eq!(timed_out.poll(), NetworkReplyFlushAckStatus::TimedOut);
    assert_eq!(timed_out.poll(), NetworkReplyFlushAckStatus::TimedOut);
    assert!(timeout_identity.same_delivery_occurrence(timed_out.identity()));
}

#[test]
fn reply_flush_test_fixture_binds_exact_canonical_post_and_opaque_actor() {
    let authenticated_source = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let mut routes = NetworkReplyRouteTestFixture::new(authenticated_source.clone());
    let route = routes.mint(semantic_target.clone());
    let post = Post {
        data: DeferredProgressMsg::Lane(91),
        peer_id: semantic_target,
        priority: Priority::Low,
    };
    let (mut first_control, first) = NetworkReplyFlushAckTestFixture::for_reply(&post, &route);
    let (mut second_control, second) = NetworkReplyFlushAckTestFixture::for_reply(&post, &route);

    assert!(first.identity().is_bound_to_canonical_reply(&post));
    assert!(first.identity().is_bound_to_delivery(&route));
    assert!(first.identity().is_authenticated_via(&authenticated_source));
    assert!(first.identity().ticket_rank() >= 1);
    assert_eq!(first.identity().reply_writer_timeout_attempt(), 0);
    assert_eq!(
        first.identity().ticket_stream_wire_bytes(),
        ncore::encoded_payload_len(&post.data)
            .expect("test reply payload must have a canonical Norito encoding")
            .max(1)
    );
    assert!(
        !first.identity().same_ticket_identity(second.identity()),
        "separate synthetic actors cannot alias an opaque ticket"
    );
    assert!(first_control.flush());
    assert!(second_control.close());
}

#[test]
fn reply_flush_identity_requires_and_exposes_timeout_attempt() {
    let authenticated_source = PeerId::from(KeyPair::random().public_key().clone());
    let semantic_target = PeerId::from(KeyPair::random().public_key().clone());
    let mut routes = NetworkReplyRouteTestFixture::new(authenticated_source);
    let route = routes.mint(semantic_target.clone());
    let post = Post {
        data: DeferredProgressMsg::Lane(92),
        peer_id: semantic_target,
        priority: Priority::High,
    };
    let (_control, completion) =
        NetworkReplyFlushAckTestFixture::for_reply_at_attempt(&post, &route, 7);
    assert_eq!(completion.identity().reply_writer_timeout_attempt(), 7);

    let mut missing_attempt_ticket = completion.identity().ticket.clone();
    missing_attempt_ticket.shape.reply_writer_timeout_attempt = None;
    assert!(
        NetworkReplyFlushIdentity::from_admitted_ticket(missing_attempt_ticket).is_none(),
        "reply flush identity construction must reject a missing timeout generation"
    );

    let mut broadcast_ticket = completion.identity().ticket.clone();
    broadcast_ticket.shape.broadcast = true;
    assert!(
        NetworkReplyFlushIdentity::from_admitted_ticket(broadcast_ticket).is_none(),
        "reply flush identity construction must reject a broadcast-shaped ticket"
    );

    let mut wrong_authority_ticket = completion.identity().ticket.clone();
    wrong_authority_ticket.shape.authority = Some(ProgressAuthorityIdentity::Reply(
        completion
            .identity()
            .connection_tenure_ordinal()
            .wrapping_add(1),
    ));
    assert!(
        NetworkReplyFlushIdentity::from_admitted_ticket(wrong_authority_ticket).is_none(),
        "reply flush identity construction must reject the wrong shape authority"
    );

    let mut wrong_source_ticket = completion.identity().ticket.clone();
    wrong_source_ticket.source.target = Some(PeerId::from(KeyPair::random().public_key().clone()));
    assert!(
        NetworkReplyFlushIdentity::from_admitted_ticket(wrong_source_ticket).is_none(),
        "reply flush identity construction must reject the wrong authenticated source"
    );
}

#[test]
fn reply_admission_rejects_retargeting_foreign_handles_and_wrong_tickets() {
    let (handle, _safety_rx, mut progress_rx, _high_rx, _low_rx) =
        handle_with_network_receivers::<DeferredProgressMsg>();
    let (
        foreign_handle,
        _foreign_safety_rx,
        _foreign_progress_rx,
        _foreign_high_rx,
        _foreign_low_rx,
    ) = handle_with_network_receivers::<DeferredProgressMsg>();
    let delivery_peer = PeerId::from(KeyPair::random().public_key().clone());
    let origin_a = PeerId::from(KeyPair::random().public_key().clone());
    let origin_b = PeerId::from(KeyPair::random().public_key().clone());
    let tenure = test_reply_tenure(&handle.reply_route_owner, delivery_peer.clone(), 40, 20);
    let route_a = NetworkReplyRoute::new(origin_a.clone(), Arc::clone(&tenure), 20);
    let route_b = NetworkReplyRoute::new(origin_b.clone(), tenure, 21);
    let equal_ordinal_different_tenure_b = NetworkReplyRoute::new(
        origin_b.clone(),
        test_reply_tenure(&handle.reply_route_owner, delivery_peer.clone(), 42, 20),
        22,
    );
    let reconnected_b = NetworkReplyRoute::new(
        origin_b.clone(),
        test_reply_tenure(&handle.reply_route_owner, delivery_peer, 41, 21),
        23,
    );
    let post = |peer_id, marker| Post {
        data: DeferredProgressMsg::Lane(marker),
        peer_id,
        priority: Priority::High,
    };

    assert!(matches!(
        handle.post_reply_recoverable(post(origin_b.clone(), 0), &route_a, None),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));
    assert!(matches!(
        foreign_handle.post_reply_recoverable(post(origin_a.clone(), 1), &route_a, None),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));

    handle
        .post_reply_recoverable(post(origin_a, 2), &route_a, None)
        .expect("first relayed origin owns the authenticated source lane");
    let ticket = match handle.post_reply_recoverable(post(origin_b.clone(), 3), &route_b, None) {
        Err(NetworkActorAdmissionError::Backpressured {
            ticket: Some(ticket),
            rank: 1,
            ..
        }) => ticket,
        other => panic!("second origin behind one hub must wait at rank one: {other:?}"),
    };
    assert_eq!(route_a.source_key(), route_b.source_key());
    assert!(matches!(
        handle.post_reply_recoverable(
            post(origin_b.clone(), 3),
            &equal_ordinal_different_tenure_b,
            Some(ticket),
        ),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));

    let reconnect_ticket =
        match handle.post_reply_recoverable(post(origin_b.clone(), 3), &route_b, None) {
            Err(NetworkActorAdmissionError::Backpressured {
                ticket: Some(ticket),
                rank: 1,
                ..
            }) => ticket,
            other => panic!("same source must regain rank one after collision: {other:?}"),
        };
    assert!(matches!(
        handle.post_reply_recoverable(
            post(origin_b.clone(), 3),
            &reconnected_b,
            Some(reconnect_ticket),
        ),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));

    let request_ticket =
        match handle.post_reply_recoverable(post(origin_b.clone(), 4), &route_b, None) {
            Err(NetworkActorAdmissionError::Backpressured {
                ticket: Some(ticket),
                rank: 1,
                ..
            }) => ticket,
            other => panic!("same source remains fairly queued: {other:?}"),
        };
    assert!(matches!(
        handle.post_reply_recoverable(post(origin_b, 5), &route_b, Some(request_ticket)),
        Err(NetworkActorAdmissionError::Rejected {
            reason: NetworkActorAdmissionRejection::InvalidTicket,
            ..
        })
    ));
    drop(
        progress_rx
            .try_recv()
            .expect("first reply remains actor-owned"),
    );
}

#[test]
fn subscribe_with_filter_returns_error_when_closed() {
    let handle = NetworkBaseHandle::<DummyMsg, ChaCha20Poly1305>::closed_for_tests();
    let (tx, _rx) = mpsc::channel(1);
    assert!(
        handle
            .subscribe_to_peers_messages_with_filter(tx, SubscriberFilter::All)
            .is_err()
    );
}

#[test]
fn runtime_from_handshake_accepts_signed_ticket_with_configured_key() {
    let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keygen");
    let mut handshake = ActualSoranetHandshake::default();
    handshake.pow.required = true;
    handshake.pow.difficulty = 1;
    handshake.pow.puzzle = None;
    handshake.pow.signed_ticket_public_key = Some(keypair.public_key().to_vec());

    let config = runtime_from_handshake(handshake).expect("runtime");

    let mut rng = StdRng::seed_from_u64(7);
    let transcript = iroha_crypto::soranet::pow::derive_admission_transcript(
        b"network-runtime-test-client-hello",
    );
    let minted = config
        .mint_challenge_ticket(&transcript, &mut rng)
        .expect("mint ticket")
        .expect("ticket bytes");
    let ticket_bytes = minted.ticket.expect("ticket bytes present");
    let ticket =
        iroha_crypto::soranet::pow::Ticket::parse(&ticket_bytes).expect("parse minted ticket");

    let signed = iroha_crypto::soranet::pow::SignedTicket::sign(
        ticket,
        &iroha_crypto::soranet::handshake::DEFAULT_DESCRIPTOR_COMMIT,
        &transcript,
        keypair.secret_key(),
    )
    .expect("sign ticket");

    let admission = config
        .verify_challenge_ticket(&signed.encode(), &transcript)
        .expect("verify signed ticket")
        .expect("admission");
    assert_eq!(admission.pow.difficulty(), 1);
}

fn default_accept_params() -> AcceptThrottleParams {
    AcceptThrottleParams::new(
        None,
        None,
        iroha_config::parameters::defaults::network::ACCEPT_PREFIX_V4_BITS,
        iroha_config::parameters::defaults::network::ACCEPT_PREFIX_V6_BITS,
        None,
        None,
        iroha_config::parameters::defaults::network::MAX_ACCEPT_BUCKETS.get(),
        iroha_config::parameters::defaults::network::ACCEPT_BUCKET_IDLE,
    )
}

fn accept_params_with(
    max_buckets: usize,
    bucket_idle: Duration,
    prefix_rate: Option<f64>,
    ip_rate: Option<f64>,
) -> AcceptThrottleParams {
    AcceptThrottleParams::new(
        prefix_rate,
        None,
        iroha_config::parameters::defaults::network::ACCEPT_PREFIX_V4_BITS,
        iroha_config::parameters::defaults::network::ACCEPT_PREFIX_V6_BITS,
        ip_rate,
        None,
        max_buckets,
        bucket_idle,
    )
}

fn enter_test_runtime() -> Option<tokio::runtime::EnterGuard<'static>> {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    if tokio::runtime::Handle::try_current().is_ok() {
        return None;
    }
    let rt = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .expect("test runtime should build")
    });
    Some(rt.enter())
}

fn trust_gossip_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .expect("trust gossip test lock poisoned")
}

fn queue_depth_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .expect("queue depth test lock poisoned")
}

fn deferred_send_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .expect("deferred send test lock poisoned")
}

fn dummy_relay_frame(origin: PeerId, target: &PeerId, priority: Priority) -> WireMessage<DummyMsg> {
    relay_frame(origin, target, priority, DummyMsg)
}

fn relay_frame<T: Pload>(
    origin: PeerId,
    target: &PeerId,
    priority: Priority,
    payload: T,
) -> WireMessage<T> {
    RelayMessage::new(
        origin,
        RelayTarget::Direct(target.clone()),
        DEFAULT_RELAY_TTL,
        priority,
        payload,
    )
}

fn insert_ref_peer<T: Pload>(
    network: &mut NetworkBase<T, ChaCha20Poly1305>,
    peer_id: PeerId,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    handle: PeerHandle<WireMessage<T>>,
    trust_gossip: bool,
) {
    network.peers.insert(
        peer_id,
        RefPeer {
            handle,
            conn_id,
            p2p_addr: peer_addr,
            disambiguator: 0,
            relay_role: RelayRole::Disabled,
            trust_gossip,
        },
    );
}

fn insert_dummy_ref_peer(
    network: &mut NetworkBase<DummyMsg, ChaCha20Poly1305>,
    peer_id: PeerId,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    handle: PeerHandle<WireMessage<DummyMsg>>,
) {
    insert_ref_peer(network, peer_id, peer_addr, conn_id, handle, true);
}

type DummyTestNetwork = NetworkBase<DummyMsg, ChaCha20Poly1305>;
type DummyTestReceivers = crate::peer::handles::TestPeerHandleReceivers<WireMessage<DummyMsg>>;
type ProgressTestNetwork = NetworkBase<DeferredProgressMsg, ChaCha20Poly1305>;
type ProgressTestReceivers =
    crate::peer::handles::TestPeerHandleReceivers<WireMessage<DeferredProgressMsg>>;
type DummyMessageReceiver =
    tokio::sync::oneshot::Receiver<crate::peer::message::PeerMessageSenders<WireMessage<DummyMsg>>>;

fn dummy_test_session(
    network: &mut DummyTestNetwork,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    capacity: usize,
) -> (PeerId, DummyTestReceivers) {
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let receivers = dummy_test_session_for(network, peer_id.clone(), peer_addr, conn_id, capacity);
    (peer_id, receivers)
}

fn dummy_test_session_for(
    network: &mut DummyTestNetwork,
    peer_id: PeerId,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    capacity: usize,
) -> DummyTestReceivers {
    let (handle, receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(capacity);
    insert_dummy_ref_peer(network, peer_id, peer_addr, conn_id, handle);
    receivers
}

fn closed_dummy_test_session(
    network: &mut DummyTestNetwork,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    capacity: usize,
) -> PeerId {
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let (handle, receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(capacity);
    drop(receivers);
    insert_dummy_ref_peer(network, peer_id.clone(), peer_addr, conn_id, handle);
    peer_id
}

fn full_dummy_test_session(
    network: &mut DummyTestNetwork,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
) -> (PeerId, DummyTestReceivers) {
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let (handle, receivers) = crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    handle
        .post(dummy_relay_frame(
            network.self_id.clone(),
            &peer_id,
            Priority::High,
        ))
        .expect("test peer queue prefill should succeed");
    insert_dummy_ref_peer(network, peer_id.clone(), peer_addr, conn_id, handle);
    (peer_id, receivers)
}

fn dummy_peer_session(
    network: &mut DummyTestNetwork,
    peer: &Peer,
    conn_id: ConnectionId,
    capacity: usize,
) -> DummyTestReceivers {
    dummy_test_session_for(
        network,
        peer.id().clone(),
        peer.address().clone(),
        conn_id,
        capacity,
    )
}

fn progress_test_session(
    network: &mut ProgressTestNetwork,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    capacity: usize,
) -> (PeerId, ProgressTestReceivers) {
    let peer_id = PeerId::from(KeyPair::random().public_key().clone());
    let receivers =
        progress_test_session_for(network, peer_id.clone(), peer_addr, conn_id, capacity);
    (peer_id, receivers)
}

fn progress_test_session_for(
    network: &mut ProgressTestNetwork,
    peer_id: PeerId,
    peer_addr: SocketAddr,
    conn_id: ConnectionId,
    capacity: usize,
) -> ProgressTestReceivers {
    let (handle, receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DeferredProgressMsg>>(capacity);
    insert_ref_peer(network, peer_id, peer_addr, conn_id, handle, true);
    receivers
}

fn connect_dummy_peer(
    network: &mut DummyTestNetwork,
    peer: &Peer,
    connection_id: ConnectionId,
    disambiguator: u64,
    relay_role: RelayRole,
) -> (DummyTestReceivers, DummyMessageReceiver) {
    let (ready_peer_handle, receivers) =
        crate::peer::handles::test_peer_handle::<WireMessage<DummyMsg>>(1);
    let (peer_message_sender, peer_message_receiver) = tokio::sync::oneshot::channel();
    network.peer_connected(Connected {
        peer: peer.clone(),
        connection_id,
        ready_peer_handle,
        peer_message_sender,
        delivery_drain: InboundDeliveryDrain::completed_for_test(),
        disambiguator,
        relay_role,
        scion_supported: false,
        trust_gossip: true,
    });
    (receivers, peer_message_receiver)
}

fn defer_dummy_frame(
    network: &mut DummyTestNetwork,
    peer_id: &PeerId,
    priority: Priority,
    topic: message::Topic,
    bound_connection_id: Option<ConnectionId>,
    inserted_at: tokio::time::Instant,
) -> DeferredEnqueueOutcome {
    network.deferred_send_queue.enqueue(
        peer_id.clone(),
        dummy_relay_frame(network.self_id.clone(), peer_id, priority),
        topic,
        bound_connection_id,
        inserted_at,
    )
}

fn defer_other(
    network: &mut DummyTestNetwork,
    peer_id: &PeerId,
    priority: Priority,
    bound_connection_id: Option<ConnectionId>,
    inserted_at: tokio::time::Instant,
) -> DeferredEnqueueOutcome {
    defer_dummy_frame(
        network,
        peer_id,
        priority,
        message::Topic::Other,
        bound_connection_id,
        inserted_at,
    )
}

fn queue_dummy(
    queue: &mut DeferredPeerFrameQueue<DummyMsg>,
    peer_id: &PeerId,
    priority: Priority,
    topic: message::Topic,
    bound_connection_id: Option<ConnectionId>,
    inserted_at: tokio::time::Instant,
) -> DeferredEnqueueOutcome {
    queue.enqueue(
        peer_id.clone(),
        dummy_relay_frame(peer_id.clone(), peer_id, priority),
        topic,
        bound_connection_id,
        inserted_at,
    )
}

fn queue_route(
    queue: &mut DeferredPeerFrameQueue<RouteMsg>,
    peer_id: &PeerId,
    priority: Priority,
    payload: RouteMsg,
    topic: message::Topic,
    bound_connection_id: Option<ConnectionId>,
    inserted_at: tokio::time::Instant,
) -> DeferredEnqueueOutcome {
    queue.enqueue(
        peer_id.clone(),
        relay_frame(peer_id.clone(), peer_id, priority, payload),
        topic,
        bound_connection_id,
        inserted_at,
    )
}

fn progress_message(peer: Peer, payload: DeferredProgressMsg) -> PeerMessage<DeferredProgressMsg> {
    PeerMessage::new(peer, payload, 1)
}

fn test_reply_tenure(
    owner: &Arc<()>,
    delivery_peer: PeerId,
    connection_id: ConnectionId,
    connection_ordinal: u128,
) -> Arc<ReliableReplyRouteTenure> {
    Arc::new(ReliableReplyRouteTenure {
        owner: Arc::clone(owner),
        _source_credits: crate::peer::message::AuthenticatedSourceCredits::new(1),
        delivery_peer,
        connection_id,
        connection_ordinal,
        source_capacity: 8,
        delivery_active: AtomicBool::new(true),
        reply_writable: AtomicBool::new(true),
        delivery_drain: InboundDeliveryDrain::completed_for_test(),
        termination_seen: AtomicBool::new(false),
    })
}

fn reserve_direct_lane_actor_lease(
    handle: &NetworkBaseHandle<DeferredProgressMsg, ChaCha20Poly1305>,
    peer_id: &PeerId,
    tag: u8,
    failure: &'static str,
) -> NetworkActorProgressLease {
    let direct = NetworkMessage::Post(Post {
        data: DeferredProgressMsg::Lane(tag),
        peer_id: peer_id.clone(),
        priority: Priority::High,
    });
    let direct_bytes = handle
        .outbound_actor_wire_bytes_recoverable(&direct, message::Topic::Consensus)
        .expect("count direct fixture");
    let direct_source = ActorProgressSource::for_message(&direct).expect("direct target source");
    let ProgressLeaseAttempt::Ready {
        lease,
        ticket: mut admission,
    } = handle.network_actor_progress_budget.try_reserve_for_source(
        direct_bytes,
        ProgressTicketShape {
            topic: message::Topic::Consensus,
            stream_wire_bytes: direct_bytes,
            broadcast: false,
            reply_writer_timeout_attempt: None,
            request_digest: progress_ticket_request_digest(&direct),
            authority: None,
        },
        direct_source,
        None,
        None,
    )
    else {
        panic!("{failure}");
    };
    admission.commit();
    lease
}

fn replace_test_authenticated_source_geometry(
    network: &mut NetworkBase<DummyMsg, ChaCha20Poly1305>,
    max_sources: usize,
    protected_sources: Option<HashSet<PeerId>>,
) {
    let geometry = crate::peer::AuthenticatedSourceGeometry::new(max_sources);
    network.inbound_frame_byte_budgets =
        crate::peer::InboundFrameByteBudgets::new_with_source_geometry(4, 4, 4, geometry.clone())
            .expect("test inbound source geometry");
    network.outbound_post_byte_budgets =
        crate::peer::OutboundPostByteBudgets::new_with_source_geometry(4, 4, 4, geometry)
            .expect("test outbound source geometry");
    network.max_total_connections = Some(max_sources);
    if let Some(protected_sources) = protected_sources {
        assert!(
            network
                .inbound_frame_byte_budgets
                .install_protected_sources(protected_sources)
        );
    }
}

#[allow(clippy::too_many_lines)]
fn bare_network() -> Option<NetworkBase<DummyMsg, ChaCha20Poly1305>> {
    bare_network_with::<DummyMsg>()
}

fn bare_network_with<T: Pload + message::ClassifyTopic>() -> Option<NetworkBase<T, ChaCha20Poly1305>>
{
    let _guard = enter_test_runtime();
    let key_pair = KeyPair::random();
    let std_listener = match std::net::TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return None,
        Err(e) => panic!("listener bind failed: {e:?}"),
    };
    let listen_addr_std = std_listener.local_addr().unwrap();
    let listener_clone = std_listener.try_clone().unwrap();
    listener_clone.set_nonblocking(true).unwrap();
    let listener = match TcpListener::from_std(listener_clone) {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return None,
        Err(e) => panic!("tcp listener from_std failed: {e:?}"),
    };

    let (_subscribe_tx, subscribe_rx) = mpsc::channel::<Subscriber<T>>(1);
    let (_update_topology_tx, update_topology_rx) = control_update_channel();
    let (_update_peers_tx, update_peers_rx) = control_update_channel();
    let (_update_trusted_tx, update_trusted_peers_receiver) = control_update_channel();
    let (_update_acl_tx, update_acl_rx) = control_update_channel();
    let (_update_handshake_tx, update_handshake_rx) = control_update_channel();
    let (_update_consensus_caps_tx, update_consensus_caps_receiver) =
        consensus_caps_update_channel();
    let (peer_message_hi_tx, peer_message_hi_rx) = mpsc::channel::<PeerMessage<WireMessage<T>>>(1);
    let (peer_message_lo_tx, peer_message_lo_rx) = mpsc::channel::<PeerMessage<WireMessage<T>>>(1);
    let (service_message_tx, service_message_rx) =
        mpsc::channel::<ServiceMessage<WireMessage<T>>>(4);
    let (_network_hi_tx, network_message_high_rx) = net_channel::channel_with_capacity(1);
    let (_network_lo_tx, network_message_low_rx) = net_channel::channel_with_capacity(1);
    let (online_peers_tx, _online_peers_rx) = watch::channel(HashSet::new());
    let (online_peer_capabilities_tx, _online_peer_capabilities_rx) =
        watch::channel(HashMap::new());
    let (_update_peer_capabilities_tx, update_peer_capabilities_receiver) =
        control_update_channel();

    let soranet = Arc::new(SoranetHandshakeConfig::defaults());

    Some(NetworkBase {
        listen_addr: listen_addr_std.into(),
        listener_tasks: Vec::new(),
        peer_tasks: Vec::new(),
        public_address: listen_addr_std.into(),
        relay_role: RelayRole::Disabled,
        relay_mode: iroha_config::parameters::actual::RelayMode::Disabled,
        relay_hub_addresses: Vec::new(),
        relay_hub_peer: None,
        relay_trusted_peers: HashSet::new(),
        relay_ttl: DEFAULT_RELAY_TTL,
        trust_gossip_config: true,
        trust_gossip: true,
        self_id: PeerId::from(key_pair.public_key().clone()),
        address_book: HashMap::new(),
        peer_reputations: PeerReputationBook::default(),
        soranet_handshake: soranet,
        peers: HashMap::new(),
        connecting_peers: HashMap::new(),
        outbound_connections: HashSet::new(),
        listener,
        key_pair,
        subscribers_to_peers_messages: Vec::new(),
        unrouted_reliable_deliveries: VecDeque::new(),
        subscribe_to_peers_messages_receiver: subscribe_rx,
        online_peers_sender: online_peers_tx,
        online_peer_capabilities_sender: online_peer_capabilities_tx,
        reliable_broadcast_topology: Arc::new(Mutex::new(ReliableProgressTopology::empty())),
        reliable_direct_topology: Arc::new(Mutex::new(ReliableProgressTopology::empty())),
        reply_route_owner: Arc::new(()),
        reply_route_tenures: HashMap::new(),
        next_reply_connection_ordinal: 0,
        next_reply_delivery_ordinal: 0,
        pending_reply_source_authority: PendingReplySourceAuthority::default(),
        pending_configured_hub_source: None,
        network_actor_progress_budget: test_network_actor_progress_budget(),
        update_topology_receiver: update_topology_rx,
        update_peers_receiver: update_peers_rx,
        update_peer_capabilities_receiver,
        update_trusted_peers_receiver,
        update_acl_receiver: update_acl_rx,
        update_handshake_receiver: update_handshake_rx,
        update_consensus_caps_receiver,
        network_message_high_receiver: network_message_high_rx,
        network_message_safety_receiver: super::net_channel::channel_with_capacity(1).1,
        network_message_progress_receiver: super::net_channel::channel_with_capacity(1).1,
        network_message_low_receiver: network_message_low_rx,
        peer_message_high_receiver: peer_message_hi_rx,
        peer_message_safety_receiver: mpsc::channel(1).1,
        peer_message_low_receiver: peer_message_lo_rx,
        peer_message_high_sender: peer_message_hi_tx,
        peer_message_safety_sender: mpsc::channel(1).0,
        peer_message_low_sender: peer_message_lo_tx,
        service_message_receiver: service_message_rx,
        service_message_sender: service_message_tx,
        current_conn_id: 0,
        requested_topology: HashSet::new(),
        current_topology: HashSet::new(),
        current_peers_addresses: Vec::new(),
        chain_id: ChainId::from("test-chain"),
        consensus_caps: None,
        consensus_reconnect_generation: ReconnectGeneration::default(),
        confidential_caps: None,
        crypto_caps: None,
        peer_capabilities: HashMap::new(),
        post_queue_cap: 4,
        outbound_frame_queue_limits: OutboundFrameQueueLimits::default(),
        outbound_post_byte_budgets: OutboundPostByteBudgets::default(),
        inbound_frame_byte_budgets: crate::peer::InboundFrameByteBudgets::default(),
        inbound_dispatch_byte_budgets: crate::peer::InboundDispatchByteBudgets::default(),
        authenticated_source_credit_capacity: 1,
        debug_packet_loss_outbound_percent: 0,
        debug_packet_loss_outbound_counter: 0,
        debug_packet_loss_inbound_percent: 0,
        debug_packet_loss_inbound_counter: 0,
        dns_refresh_interval: None,
        dns_refresh_ttl: None,
        dns_last_refresh: HashMap::new(),
        topology_update_interval: iroha_config::parameters::defaults::network::PEER_GOSSIP_PERIOD,
        dns_pending_refresh: HashSet::new(),
        idle_timeout: Duration::from_millis(50),
        reply_writer_flush_timeout:
            iroha_config::parameters::defaults::network::REPLY_WRITER_FLUSH_TIMEOUT,
        dial_timeout: iroha_config::parameters::defaults::network::DIAL_TIMEOUT,
        tcp_nodelay: true,
        tcp_keepalive: None,
        connect_startup_delay_until: tokio::time::Instant::now(),
        quic_enabled: false,
        quic_datagrams_enabled: false,
        quic_datagram_max_payload_bytes: 0,
        quic_dialer: None,
        local_scion_supported: false,
        tls_enabled: false,
        tls_fallback_to_plain: false,
        prefer_ws_fallback: false,
        proxy_policy: crate::transport::ProxyPolicy::disabled(),
        proxy_tls_verify: true,
        proxy_tls_pinned_cert_der: None,
        allowlist_only: false,
        allow_keys: HashSet::new(),
        deny_keys: HashSet::new(),
        allow_nets: Vec::new(),
        deny_nets: Vec::new(),
        retry_backoff: HashMap::new(),
        pending_connects: Vec::new(),
        deferred_send_queue: DeferredPeerFrameQueue::new(
            iroha_config::parameters::defaults::network::DEFERRED_SEND_MAX_PER_PEER,
            iroha_config::parameters::defaults::network::DEFERRED_SEND_MAX_BYTES_PER_PEER,
            Duration::from_millis(
                iroha_config::parameters::defaults::network::DEFERRED_SEND_TTL_MS,
            ),
        ),
        happy_eyeballs_stagger: Duration::from_millis(10),
        addr_ipv6_first: false,
        last_active: HashMap::new(),
        incoming_pending: HashSet::new(),
        incoming_active: HashSet::new(),
        terminating_connections: HashSet::new(),
        max_incoming: None,
        max_total_connections: None,
        accept_params: default_accept_params(),
        accept_prefix_buckets: HashMap::new(),
        accept_ip_buckets: HashMap::new(),
        sampler_high_queue_warn: LogSampler::new(),
        sampler_low_queue_warn: LogSampler::new(),
        sampler_accept_err: LogSampler::new(),
        low_rate_per_sec: None,
        low_burst: None,
        low_buckets: HashMap::new(),
        low_bytes_per_sec: None,
        low_bytes_burst: None,
        low_bytes_buckets: HashMap::new(),
        max_frame_bytes: 1024,
        cap_consensus: 1024,
        cap_control: 1024,
        cap_block_sync: 1024,
        cap_tx_gossip: 1024,
        cap_peer_gossip: 1024,
        cap_health: 1024,
        cap_other: 1024,
        disconnect_on_post_overflow: false,
        _encryptor: core::marker::PhantomData,
    })
}

#[tokio::test(flavor = "current_thread")]
async fn safety_flood_cannot_starve_service_work_or_shutdown() {
    let Some(mut network) = bare_network_with::<SafetyMsg>() else {
        return;
    };
    let (subscriber_tx, subscriber_rx) = mpsc::channel(1);
    network.subscribe_to_peers_messages_receiver = subscriber_rx;
    let (high_tx, high_rx) = net_channel::channel_with_capacity(1);
    network.network_message_high_receiver = high_rx;
    let (low_tx, low_rx) = net_channel::channel_with_capacity(1);
    network.network_message_low_receiver = low_rx;
    let (safety_tx, safety_rx) = net_channel::channel_with_capacity(128);
    network.network_message_safety_receiver = safety_rx;
    let service_tx = network.service_message_sender.clone();
    // This white-box stress bypasses source admission to keep the safety
    // receiver continuously ready. Use a direct target because reliable
    // broadcasts may enter the actor only after targetized admission has
    // attached its exact topology-membership source.
    let flood_target = PeerId::from(KeyPair::random().public_key().clone());
    for _ in 0..128 {
        safety_tx
            .try_send(admitted_test_network_message(NetworkMessage::Post(Post {
                data: SafetyMsg(0),
                peer_id: flood_target.clone(),
                priority: Priority::High,
            })))
            .expect("safety flood prefill should fit");
    }

    let shutdown = ShutdownSignal::new();
    let actor = tokio::spawn(network.run(shutdown.clone()));
    let flood_tx = safety_tx.clone();
    let flood_target = flood_target.clone();
    let flood = tokio::spawn(async move {
        loop {
            if flood_tx
                .send(admitted_test_network_message(NetworkMessage::Post(Post {
                    data: SafetyMsg(0),
                    peer_id: flood_target.clone(),
                    priority: Priority::High,
                })))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    service_tx
        .send(ServiceMessage::InboundAsk {
            conn_id: 900,
            remote_addr: "127.0.0.1:39000".parse().expect("valid loopback address"),
            reply: reply_tx,
        })
        .await
        .expect("service work should enter its bounded queue");

    assert!(
        tokio::time::timeout(Duration::from_secs(1), reply_rx)
            .await
            .expect("safety flood must not starve service work")
            .expect("network actor must answer inbound admission"),
        "loopback admission should be allowed by the default test policy"
    );
    shutdown.send();
    tokio::time::timeout(Duration::from_secs(1), actor)
        .await
        .expect("safety flood must not starve shutdown")
        .expect("network actor must exit cleanly");
    flood
        .await
        .expect("flood task must exit after actor shutdown");
    drop((subscriber_tx, high_tx, low_tx, safety_tx));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn continuously_ready_topology_updates_do_not_starve_shutdown() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let (subscriber_guard, subscriber_receiver) = mpsc::channel(1);
    network.subscribe_to_peers_messages_receiver = subscriber_receiver;
    let (network_high_guard, network_high_receiver) = net_channel::channel_with_capacity(1);
    network.network_message_high_receiver = network_high_receiver;
    let (network_low_guard, network_low_receiver) = net_channel::channel_with_capacity(1);
    network.network_message_low_receiver = network_low_receiver;
    let (topology_sender, topology_receiver) = control_update_channel();
    network.update_topology_receiver = topology_receiver;

    let shutdown = ShutdownSignal::new();
    let mut actor = tokio::spawn(network.run(shutdown.clone()));
    let flooding = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flood_flag = Arc::clone(&flooding);
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let flood = std::thread::spawn(move || {
        send_control_update(
            &topology_sender,
            "topology",
            message::UpdateTopology(HashSet::new()),
        );
        let _ = started_sender.send(());
        while flood_flag.load(Ordering::Acquire) {
            send_control_update(
                &topology_sender,
                "topology",
                message::UpdateTopology(HashSet::new()),
            );
        }
    });
    tokio::time::timeout(Duration::from_secs(1), started_receiver)
        .await
        .expect("topology flood must start")
        .expect("topology flood task must stay alive");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        !actor.is_finished(),
        "network actor exited before shutdown was requested"
    );

    shutdown.send();
    let stopped_while_flooding = tokio::time::timeout(Duration::from_secs(5), &mut actor).await;
    flooding.store(false, Ordering::Release);
    flood.join().expect("topology flood thread must not panic");
    drop(subscriber_guard);
    drop(network_high_guard);
    drop(network_low_guard);

    if let Ok(actor_result) = stopped_while_flooding {
        actor_result.expect("network actor must not panic");
    } else {
        tokio::time::timeout(Duration::from_secs(1), actor)
            .await
            .expect("network actor must stop after the flood ends")
            .expect("network actor must not panic");
        panic!("a continuously ready topology slot starved network shutdown");
    }
}

#[test]
fn service_messages_are_pre_drained_ahead_of_saturated_high_queue() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let (high_sender, high_receiver) =
        net_channel::channel_with_capacity(NETWORK_HIGH_ACTOR_DRAIN_SATURATED);
    network.network_message_high_receiver = high_receiver;
    for _ in 0..NETWORK_HIGH_ACTOR_DRAIN_SATURATED {
        high_sender
            .try_send(admitted_test_network_message(NetworkMessage::Broadcast(
                Broadcast {
                    data: DummyMsg,
                    priority: Priority::High,
                },
            )))
            .expect("high-priority saturation fixture must fit its queue");
    }

    let conn_id = 42;
    let (reply_sender, mut reply_receiver) = tokio::sync::oneshot::channel();
    network
        .service_message_sender
        .try_send(ServiceMessage::InboundAsk {
            conn_id,
            remote_addr: "127.0.0.1:12345".parse().expect("valid test address"),
            reply: reply_sender,
        })
        .expect("service fixture must fit its queue");

    assert_eq!(network.drain_service_messages(SERVICE_MESSAGE_BUDGET), 1);
    assert!(
        reply_receiver
            .try_recv()
            .expect("admission reply must be produced before bulk work")
    );
    assert!(network.incoming_pending.contains(&conn_id));
    assert_eq!(
        network.network_message_high_receiver.len(),
        NETWORK_HIGH_ACTOR_DRAIN_SATURATED,
        "service pre-drain must run before any saturated high-queue batch"
    );
}

#[test]
fn authenticated_rejection_releases_pending_connection_capacity() {
    let Some(mut network) = bare_network() else {
        return;
    };
    let conn_id = 73;
    let peer = Peer::new(
        socket_addr!(127.0.0.1:12073),
        KeyPair::random().public_key().clone(),
    );
    network.max_total_connections = Some(1);
    network.incoming_pending.insert(conn_id);
    assert!(
        network.exceeds_caps(),
        "pending handshake must consume the cap"
    );

    network.peer_terminated(Terminated {
        peer: Some(peer),
        conn_id,
    });

    assert!(
        !network.incoming_pending.contains(&conn_id),
        "an authenticated connection rejected before activation must not leak its pending slot"
    );
    assert!(
        !network.exceeds_caps(),
        "the released pending slot must be available to a later connection"
    );
}
