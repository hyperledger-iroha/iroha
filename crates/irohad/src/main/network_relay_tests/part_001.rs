use std::{num::NonZeroU64, time::Duration};

use iroha_core::{
    MAX_KURA_REPLICA_ADVERT_NETWORK_FRAME_BYTES, MAX_LANE_DRAIN_VOTE_WIRE_BYTES,
    lane_consensus::{
        LaneBlockNewViewBodyV1, LaneBlockNewViewCertificateV1, LaneBlockNewViewVoteV1,
        LaneDrainVoteV1, LaneExecutablePayloadV1,
    },
    sumeragi::{
        consensus::{LaneBlockDescriptorV1, LaneBlockProposalV1, LaneBlockQcV1, Phase},
        message::{
            BlockMessage, BlockMessageWire, KURA_REPLICA_ADVERT_VERSION_V1, KuraReplicaAdvertV1,
        },
    },
    torii_proxy::{
        TORII_PROXY_REQUEST_VERSION_V5, TORII_PROXY_RESPONSE_VERSION_V1, ToriiProxyHttpResponseV1,
        ToriiProxyRequestKindV4, ToriiProxyRequestV5, ToriiProxyResponseFormatV1,
        ToriiProxyResponseV1, ToriiReadEndpointV1, ToriiReadProxyRequestV1, ToriiRouteHintV1,
    },
};
use iroha_crypto::{Hash, HashOf, KeyPair};
use iroha_data_model::{
    ChainId,
    block::{
        BlockHeader,
        consensus_v2::{
            self, CommitCertificateRequest, ConsensusMessageV2, ConsensusMessageV2Payload,
            HeightContextId, PROTOCOL_VERSION,
        },
    },
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    merge::{LaneDrainCertificateBodyV1, LaneDrainIntentV1},
    nexus::{DataSpaceId, LaneId},
    peer::{Peer, PeerId},
};

use super::{
    BucketConfig, ConsensusIngressDropReason, ConsensusIngressLimiter, IngressRateClass,
    LowPriorityIngressDropReason, LowPriorityIngressLimiter, NetworkRelayShared, PenaltyConfig,
    SumeragiRelayClass, SumeragiRelayTerminalOutcome, obsolete_sumeragi_relay_terminal_meta,
    sumeragi_relay_class,
};

#[cfg(feature = "test-network-message-control")]
#[derive(Clone)]
struct TestReplyRoute {
    semantic_target: PeerId,
    authenticated_via: PeerId,
    active: std::sync::Arc<std::sync::atomic::AtomicBool>,
    tenure: std::sync::Arc<()>,
}

#[cfg(feature = "test-network-message-control")]
impl TestReplyRoute {
    fn new(semantic_target: PeerId, authenticated_via: PeerId) -> Self {
        Self {
            semantic_target,
            authenticated_via,
            active: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            tenure: std::sync::Arc::new(()),
        }
    }

    fn same_tenure(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.tenure, &other.tenure)
    }

    fn cancel(&self) {
        self.active
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(feature = "test-network-message-control")]
impl super::SumeragiReplyRouteLiveness for TestReplyRoute {
    fn is_active(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[cfg(feature = "test-network-message-control")]
struct TestRelayWork {
    peer: Peer,
    authenticated_via: PeerId,
    message: iroha_core::NetworkMessage,
    size_bytes: usize,
    reply_route: TestReplyRoute,
}

#[cfg(feature = "test-network-message-control")]
impl super::AuthenticatedSumeragiRelayWork for TestRelayWork {
    fn authenticated_via(&self) -> &PeerId {
        &self.authenticated_via
    }
}

#[cfg(feature = "test-network-message-control")]
fn reattach_test_reply_route(
    peer: Peer,
    message: iroha_core::NetworkMessage,
    size_bytes: usize,
    reply_route: TestReplyRoute,
) -> Result<TestRelayWork, TestReplyRoute> {
    if !super::SumeragiReplyRouteLiveness::is_active(&reply_route)
        || &reply_route.semantic_target != peer.id()
    {
        return Err(reply_route);
    }
    Ok(TestRelayWork {
        peer,
        authenticated_via: reply_route.authenticated_via.clone(),
        message,
        size_bytes,
        reply_route,
    })
}

#[cfg(feature = "test-network-message-control")]
#[test]
#[allow(clippy::too_many_lines)]
fn test_control_hold_release_preserves_live_route_and_retires_canceled_reentry() {
    use super::{
        HeldSumeragiReentry, HeldSumeragiReentryFailure, SumeragiRelayPreparationBoundary,
        SumeragiRelayPreparationBoundaryError, SumeragiRelayPreparationParts,
        SumeragiRelayTerminalOutcome, prepare_sumeragi_relay_work_boundary,
        rehydrate_held_sumeragi_relay_work, sumeragi_reply_route_terminal_if_inactive,
    };

    let (_control_dir, controller) =
        super::consensus_message_control::Controller::<TestReplyRoute>::for_tests();
    let semantic_peer = sample_peer();
    let authenticated_via = sample_peer().id().clone();
    assert_ne!(semantic_peer.id(), &authenticated_via);

    controller.drain_subsequent_messages_for_tests();
    let live_route = TestReplyRoute::new(semantic_peer.id().clone(), authenticated_via.clone());
    let expected_live_route = live_route.clone();
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            false,
            SumeragiRelayPreparationParts {
                peer: semantic_peer.clone(),
                authenticated_via: authenticated_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 101,
                reply_route: Some(live_route),
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Held
    ));
    let held = controller
        .next_release()
        .expect("take live held release")
        .expect("live occurrence must be queued for release");
    assert_eq!(held.peer, semantic_peer);
    assert_eq!(held.authenticated_via, authenticated_via);
    assert!(
        held.reply_route
            .as_ref()
            .is_some_and(|route| route.same_tenure(&expected_live_route))
    );
    let (live_sequence, live_work, live_ownership) =
        match rehydrate_held_sumeragi_relay_work(held, reattach_test_reply_route) {
            HeldSumeragiReentry::Ready {
                sequence,
                work,
                ownership,
                ..
            } => (sequence, work, ownership),
            HeldSumeragiReentry::RetireStale { .. } => panic!("live route was retired"),
            HeldSumeragiReentry::Reject { reason, .. } => {
                panic!("live route was rejected: {reason:?}")
            }
        };
    assert_eq!(live_work.authenticated_via, authenticated_via);
    assert!(live_work.reply_route.same_tenure(&expected_live_route));
    let live_reentry = prepare_sumeragi_relay_work_boundary(
        Some(&controller),
        true,
        SumeragiRelayPreparationParts {
            peer: live_work.peer,
            authenticated_via: live_work.authenticated_via,
            message: live_work.message,
            size_bytes: live_work.size_bytes,
            reply_route: Some(live_work.reply_route),
            ownership: live_ownership,
        },
    );
    let live_prepared = match live_reentry {
        SumeragiRelayPreparationBoundary::Prepared(parts) => parts,
        SumeragiRelayPreparationBoundary::Held => panic!("release was held twice"),
        SumeragiRelayPreparationBoundary::Dropped(_) => panic!("release was dropped"),
        SumeragiRelayPreparationBoundary::RetiredInactiveReplyRoute(_) => {
            panic!("live release was retired during re-entry")
        }
        SumeragiRelayPreparationBoundary::Rejected { .. } => {
            panic!("live release was rejected during re-entry")
        }
    };
    assert_eq!(live_prepared.authenticated_via, authenticated_via);
    assert!(
        live_prepared
            .reply_route
            .as_ref()
            .is_some_and(|route| route.same_tenure(&expected_live_route))
    );
    controller
        .complete_release(
            live_sequence,
            super::consensus_message_control::ReleaseOutcome::Delivered,
        )
        .expect("complete live held release");

    controller.drain_subsequent_messages_for_tests();
    let held_cancel_route =
        TestReplyRoute::new(semantic_peer.id().clone(), authenticated_via.clone());
    let cancel_while_held = held_cancel_route.clone();
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            false,
            SumeragiRelayPreparationParts {
                peer: semantic_peer.clone(),
                authenticated_via: authenticated_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 102,
                reply_route: Some(held_cancel_route),
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Held
    ));
    cancel_while_held.cancel();
    let held = controller
        .next_release()
        .expect("take canceled held release")
        .expect("canceled occurrence remains explicitly terminal");
    let held_sequence = held.sequence;
    assert!(matches!(
        rehydrate_held_sumeragi_relay_work(held, reattach_test_reply_route),
        HeldSumeragiReentry::RetireStale { sequence, .. } if sequence == held_sequence
    ));
    controller
        .complete_release(
            held_sequence,
            super::consensus_message_control::ReleaseOutcome::Retired,
        )
        .expect("retire occurrence canceled while held");

    controller.drain_subsequent_messages_for_tests();
    let cancelable_route =
        TestReplyRoute::new(semantic_peer.id().clone(), authenticated_via.clone());
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            false,
            SumeragiRelayPreparationParts {
                peer: semantic_peer.clone(),
                authenticated_via: authenticated_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 103,
                reply_route: Some(cancelable_route),
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Held
    ));
    let held = controller
        .next_release()
        .expect("take cancelable held release")
        .expect("cancelable occurrence must be queued for release");
    let (canceled_sequence, canceled_work, canceled_ownership) =
        match rehydrate_held_sumeragi_relay_work(held, reattach_test_reply_route) {
            HeldSumeragiReentry::Ready {
                sequence,
                work,
                ownership,
                ..
            } => (sequence, work, ownership),
            HeldSumeragiReentry::RetireStale { .. } => {
                panic!("route was canceled before the intended race boundary")
            }
            HeldSumeragiReentry::Reject { reason, .. } => {
                panic!("cancelable route was rejected before cancellation: {reason:?}")
            }
        };
    canceled_work.reply_route.cancel();
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            true,
            SumeragiRelayPreparationParts {
                peer: canceled_work.peer,
                authenticated_via: canceled_work.authenticated_via,
                message: canceled_work.message,
                size_bytes: canceled_work.size_bytes,
                reply_route: Some(canceled_work.reply_route),
                ownership: canceled_ownership,
            },
        ),
        SumeragiRelayPreparationBoundary::RetiredInactiveReplyRoute(_)
    ));
    controller
        .complete_release(
            canceled_sequence,
            super::consensus_message_control::ReleaseOutcome::Retired,
        )
        .expect("retire canceled held occurrence");
    assert!(
        controller
            .next_release()
            .expect("inspect post-retirement queue")
            .is_none()
    );

    let protected_peer = sample_peer();
    let rejected_via = sample_peer().id().clone();
    let independent_peer = sample_peer();
    let independent_via = sample_peer().id().clone();
    assert_ne!(protected_peer.id(), &rejected_via);
    assert_ne!(independent_peer.id(), &independent_via);
    assert_ne!(rejected_via, independent_via);

    controller.drain_subsequent_messages_for_tests();
    let protected_route = TestReplyRoute::new(protected_peer.id().clone(), rejected_via.clone());
    let expected_protected_route = protected_route.clone();
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            false,
            SumeragiRelayPreparationParts {
                peer: protected_peer.clone(),
                authenticated_via: rejected_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 201,
                reply_route: Some(protected_route),
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Held
    ));
    let independent_route =
        TestReplyRoute::new(independent_peer.id().clone(), independent_via.clone());
    let expected_independent_route = independent_route.clone();
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            false,
            SumeragiRelayPreparationParts {
                peer: independent_peer.clone(),
                authenticated_via: independent_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 202,
                reply_route: Some(independent_route),
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Held
    ));

    let missing_ownership_route =
        TestReplyRoute::new(protected_peer.id().clone(), rejected_via.clone());
    let expected_missing_ownership_route = missing_ownership_route.clone();
    assert!(matches!(
        rehydrate_held_sumeragi_relay_work(
            super::consensus_message_control::HeldMessage {
                sequence: 10_001,
                peer: protected_peer.clone(),
                authenticated_via: rejected_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 301,
                reply_route: Some(missing_ownership_route),
                ownership: None::<u64>,
            },
            reattach_test_reply_route,
        ),
        HeldSumeragiReentry::Reject {
            sequence: 10_001,
            reason: HeldSumeragiReentryFailure::MissingOwnership,
            ownership: None,
        }
    ));
    assert!(super::SumeragiReplyRouteLiveness::is_active(
        &expected_missing_ownership_route
    ));

    let unsupported_route = TestReplyRoute::new(protected_peer.id().clone(), rejected_via.clone());
    let expected_unsupported_route = unsupported_route.clone();
    assert!(matches!(
        rehydrate_held_sumeragi_relay_work(
            super::consensus_message_control::HeldMessage {
                sequence: 10_002,
                peer: protected_peer.clone(),
                authenticated_via: rejected_via.clone(),
                message: limited_msg(),
                size_bytes: 302,
                reply_route: Some(unsupported_route),
                ownership: Some(42),
            },
            reattach_test_reply_route,
        ),
        HeldSumeragiReentry::Reject {
            sequence: 10_002,
            reason: HeldSumeragiReentryFailure::UnsupportedMessage,
            ownership: Some(42),
        }
    ));
    assert!(super::SumeragiReplyRouteLiveness::is_active(
        &expected_unsupported_route
    ));

    assert!(matches!(
        rehydrate_held_sumeragi_relay_work(
            super::consensus_message_control::HeldMessage::<TestReplyRoute, u64> {
                sequence: 10_003,
                peer: protected_peer.clone(),
                authenticated_via: rejected_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 303,
                reply_route: None,
                ownership: Some(43),
            },
            reattach_test_reply_route,
        ),
        HeldSumeragiReentry::Reject {
            sequence: 10_003,
            reason: HeldSumeragiReentryFailure::MissingReplyRoute,
            ownership: Some(43),
        }
    ));

    let wrong_target = sample_peer();
    assert_ne!(protected_peer.id(), wrong_target.id());
    let mismatched_route = TestReplyRoute::new(wrong_target.id().clone(), rejected_via.clone());
    let expected_mismatched_route = mismatched_route.clone();
    assert!(matches!(
        rehydrate_held_sumeragi_relay_work(
            super::consensus_message_control::HeldMessage {
                sequence: 10_004,
                peer: protected_peer.clone(),
                authenticated_via: rejected_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 304,
                reply_route: Some(mismatched_route),
                ownership: Some(44),
            },
            reattach_test_reply_route,
        ),
        HeldSumeragiReentry::Reject {
            sequence: 10_004,
            reason: HeldSumeragiReentryFailure::RouteMismatch,
            ownership: Some(44),
        }
    ));
    assert!(super::SumeragiReplyRouteLiveness::is_active(
        &expected_mismatched_route
    ));

    let substituted_via = sample_peer().id().clone();
    assert_ne!(rejected_via, substituted_via);
    let substituted_route =
        TestReplyRoute::new(protected_peer.id().clone(), substituted_via.clone());
    let expected_substituted_route = substituted_route.clone();
    assert!(matches!(
        rehydrate_held_sumeragi_relay_work(
            super::consensus_message_control::HeldMessage {
                sequence: 10_005,
                peer: protected_peer.clone(),
                authenticated_via: rejected_via.clone(),
                message: v2_vote_msg(),
                size_bytes: 305,
                reply_route: Some(substituted_route),
                ownership: Some(45),
            },
            reattach_test_reply_route,
        ),
        HeldSumeragiReentry::Reject {
            sequence: 10_005,
            reason: HeldSumeragiReentryFailure::AuthenticatedViaMismatch,
            ownership: Some(45),
        }
    ));
    assert!(super::SumeragiReplyRouteLiveness::is_active(
        &expected_substituted_route
    ));
    assert_eq!(
        expected_substituted_route.authenticated_via,
        substituted_via
    );

    for (expected_peer, expected_via, expected_route, expected_size) in [
        (protected_peer, rejected_via, expected_protected_route, 201),
        (
            independent_peer,
            independent_via,
            expected_independent_route,
            202,
        ),
    ] {
        let held = controller
            .next_release()
            .expect("release capability after rejected reentry probes")
            .expect("rejected reentry must not consume a queued capability");
        assert_eq!(held.peer, expected_peer);
        assert_eq!(held.authenticated_via, expected_via);
        assert_eq!(held.size_bytes, expected_size);
        assert!(
            held.reply_route
                .as_ref()
                .is_some_and(|route| route.same_tenure(&expected_route))
        );
        let sequence = match rehydrate_held_sumeragi_relay_work(held, reattach_test_reply_route) {
            HeldSumeragiReentry::Ready {
                sequence,
                class: super::SumeragiRelayClass::V2,
                work,
                ownership: (),
            } => {
                assert_eq!(work.peer, expected_peer);
                assert_eq!(work.authenticated_via, expected_via);
                assert_eq!(work.size_bytes, expected_size);
                assert!(work.reply_route.same_tenure(&expected_route));
                sequence
            }
            HeldSumeragiReentry::Ready { .. }
            | HeldSumeragiReentry::RetireStale { .. }
            | HeldSumeragiReentry::Reject { .. } => {
                panic!("queued capability changed during rejected reentry probes")
            }
        };
        controller
            .complete_release(
                sequence,
                super::consensus_message_control::ReleaseOutcome::Delivered,
            )
            .expect("complete unchanged queued capability");
    }
    assert!(
        controller
            .next_release()
            .expect("inspect queue after independent source delivery")
            .is_none()
    );

    let retry_route = TestReplyRoute::new(semantic_peer.id().clone(), authenticated_via.clone());
    assert_eq!(
        sumeragi_reply_route_terminal_if_inactive(&retry_route),
        None,
        "the live route may own a retry"
    );
    retry_route.cancel();
    assert_eq!(
        sumeragi_reply_route_terminal_if_inactive(&retry_route),
        Some(SumeragiRelayTerminalOutcome::Retired),
        "cancellation before retry requeue is terminal retirement"
    );

    let fresh_route = TestReplyRoute::new(semantic_peer.id().clone(), authenticated_via.clone());
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            false,
            SumeragiRelayPreparationParts {
                peer: semantic_peer,
                authenticated_via,
                message: v2_vote_msg(),
                size_bytes: 104,
                reply_route: Some(fresh_route),
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Prepared(_)
    ));
    assert!(matches!(
        prepare_sumeragi_relay_work_boundary(
            Some(&controller),
            true,
            SumeragiRelayPreparationParts {
                peer: sample_peer(),
                authenticated_via: sample_peer().id().clone(),
                message: v2_vote_msg(),
                size_bytes: 105,
                reply_route: None,
                ownership: (),
            },
        ),
        SumeragiRelayPreparationBoundary::Rejected {
            error: SumeragiRelayPreparationBoundaryError::MissingReplyRoute,
            ..
        }
    ));
}

#[test]
fn block_message_blocking_ingress_policy_admits_only_authoritative_v2() {
    assert!(
        BlockMessage::LaneBlockProposal(sample_lane_block_proposal()).requires_blocking_ingress()
    );
    assert!(
        BlockMessage::LaneExecutablePayload(sample_lane_executable_payload())
            .requires_blocking_ingress()
    );
    assert!(
        BlockMessage::LaneBlockNewViewVote(sample_lane_block_new_view_vote())
            .requires_blocking_ingress()
    );
    assert!(
        BlockMessage::LaneBlockNewViewCertificate(sample_lane_block_new_view_certificate())
            .requires_blocking_ingress()
    );
    assert!(
        BlockMessage::LaneBlockVote(sample_lane_block_vote(Phase::Prepare))
            .requires_blocking_ingress()
    );
    assert!(
        BlockMessage::LaneBlockQc(sample_lane_block_qc(Phase::Commit)).requires_blocking_ingress()
    );
    assert!(v2_payload_chunk_block_message().requires_blocking_ingress());
    assert!(sumeragi_v2_commit_certificate_request().requires_blocking_ingress());
    assert!(kura_replica_advert_block_message().requires_blocking_ingress());
}

fn kura_replica_advert_block_message() -> BlockMessage {
    let keeper = PeerId::new(KeyPair::random().public_key().clone());
    BlockMessage::KuraReplicaAdvert(KuraReplicaAdvertV1 {
        version: KURA_REPLICA_ADVERT_VERSION_V1,
        chain_id: ChainId::from("relay-kura-advert-test"),
        height: 11,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"advert-block")),
        executed_block_wire_len: 1024,
        executed_block_wire_hash: Hash::new(b"advert-wire"),
        finality_artifact_hash: HashOf::from_untyped_unchecked(Hash::new(b"advert-finality")),
        keeper_index: 0,
        keeper,
        signature: vec![0xA5; 96],
    })
}

#[test]
fn kura_replica_advert_is_fixed_small_limited_v2_relay_work() {
    let message = kura_replica_advert_block_message();
    let network_message = sumeragi_msg(message.clone());
    let policy = ConsensusIngressLimiter::ingress_policy(&network_message);
    assert_eq!(policy.rate_class, Some(IngressRateClass::Limited));
    assert!(policy.apply_penalty);
    assert_eq!(
        sumeragi_relay_class(&network_message),
        Some(SumeragiRelayClass::V2)
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&message),
        ("KuraReplicaAdvert", Some(11), None)
    );

    let peer = sample_peer();
    let mut limiter = ConsensusIngressLimiter::new(
        None,
        None,
        None,
        None,
        None,
        None,
        PenaltyConfig {
            threshold: 0,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(1),
        },
    );
    assert_eq!(
        limiter.should_drop(
            &peer,
            &network_message,
            MAX_KURA_REPLICA_ADVERT_NETWORK_FRAME_BYTES + 1,
        ),
        Some(ConsensusIngressDropReason::Bytes)
    );
}

#[test]
fn obsolete_sumeragi_relay_message_completes_as_delivered() {
    assert_eq!(
        obsolete_sumeragi_relay_terminal_meta(&retired_vrf_commit_msg())
            .map(|(_, _, _, outcome)| outcome),
        Some(SumeragiRelayTerminalOutcome::Delivered)
    );
    assert!(obsolete_sumeragi_relay_terminal_meta(&v2_vote_msg()).is_none());
}

#[test]
fn sumeragi_v2_ingress_policy_and_metadata_match_payload_kind() {
    let chunk = v2_payload_chunk_block_message();
    let chunk_policy = ConsensusIngressLimiter::ingress_policy(&sumeragi_msg(chunk.clone()));
    assert_eq!(chunk_policy.rate_class, Some(IngressRateClass::Critical));
    assert_eq!(
        NetworkRelayShared::block_message_meta(&chunk),
        ("SumeragiV2PayloadChunk", None, None)
    );

    let request = sumeragi_v2_commit_certificate_request();
    let request_policy = ConsensusIngressLimiter::ingress_policy(&sumeragi_msg(request.clone()));
    assert_eq!(request_policy.rate_class, Some(IngressRateClass::Critical));
    assert_eq!(
        NetworkRelayShared::block_message_meta(&request),
        ("SumeragiV2CommitCertificateRequest", Some(9), None)
    );
}

pub fn sample_peer() -> Peer {
    let keypair = KeyPair::random();
    Peer::new(
        "127.0.0.1:0".parse().expect("socket address"),
        keypair.public_key().clone(),
    )
}

fn nz_u32(value: u32) -> std::num::NonZeroU32 {
    std::num::NonZeroU32::new(value).expect("non-zero")
}

pub fn sumeragi_msg(msg: BlockMessage) -> iroha_core::NetworkMessage {
    iroha_core::NetworkMessage::SumeragiBlock(std::sync::Arc::new(BlockMessageWire::new(msg)))
}

fn lane_drain_vote_msg() -> iroha_core::NetworkMessage {
    let keypair = KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::BlsNormal)
        .expect("generate lane-drain ingress fixture keypair");
    let signer = PeerId::new(keypair.public_key().clone());
    let validator_set = vec![signer.clone()];
    let body = LaneDrainCertificateBodyV1 {
        version: 1,
        intent: LaneDrainIntentV1 {
            version: 1,
            chain_id_digest: Hash::new(b"irohad-lane-drain-chain"),
            lane_id: LaneId::new(3),
            dataspace_id: DataSpaceId::new(7),
            lane_incarnation: Hash::new(b"irohad-lane-drain-incarnation"),
            close_global_height: 12,
            initial_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
                LaneId::new(3),
                DataSpaceId::new(7),
                Hash::new(b"irohad-lane-drain-incarnation"),
                4,
                Some(Hash::new(b"irohad-lane-drain-initial")),
            ),
            validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
            validator_set_hash: HashOf::new(&validator_set),
            validator_set,
            validator_count: 1,
            min_quorum: 1,
        },
        final_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
            LaneId::new(3),
            DataSpaceId::new(7),
            Hash::new(b"irohad-lane-drain-incarnation"),
            5,
            Some(Hash::new(b"irohad-lane-drain-final")),
        ),
    };
    let proof_of_possession = iroha_crypto::bls_normal_pop_prove(keypair.private_key())
        .expect("derive lane-drain fixture proof of possession");
    let bls_signature =
        iroha_crypto::Signature::try_new(keypair.private_key(), &body.signature_preimage())
            .expect("sign lane-drain ingress fixture")
            .payload()
            .to_vec();
    iroha_core::NetworkMessage::LaneDrainVote(Box::new(LaneDrainVoteV1 {
        body,
        signer,
        proof_of_possession,
        bls_signature,
    }))
}

pub fn sample_v2_round(height: u64, view: u64) -> consensus_v2::ConsensusRound {
    consensus_v2::ConsensusRound {
        context_id: consensus_v2::HeightContextId(HashOf::from_untyped_unchecked(Hash::prehashed(
            [0x61; 32],
        ))),
        height,
        view,
    }
}

pub fn sample_v2_subject() -> consensus_v2::BlockSubject {
    consensus_v2::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x62; 32])),
        payload_hash: Hash::prehashed([0x63; 32]),
    }
}

fn v2_vote_block_message() -> BlockMessage {
    BlockMessage::V2(consensus_v2::ConsensusMessageV2::new(
        consensus_v2::ConsensusMessageV2Payload::Vote(consensus_v2::Vote {
            round: sample_v2_round(5, 7),
            proposal_round: sample_v2_round(5, 7),
            phase: consensus_v2::GlobalPhase::Prepare,
            subject: sample_v2_subject(),
            execution_commitment:
                consensus_v2::ExecutionCommitment::without_topups_or_merge_carrier(
                    Hash::prehashed([0x64; 32]),
                    Hash::prehashed([0x65; 32]),
                    Hash::prehashed([0x66; 32]),
                    1,
                    Hash::prehashed([0x67; 32]),
                ),
            signer: 0,
            signature: vec![0x64],
        }),
    ))
}

fn v2_payload_chunk_block_message() -> BlockMessage {
    BlockMessage::V2(consensus_v2::ConsensusMessageV2::new(
        consensus_v2::ConsensusMessageV2Payload::PayloadChunk(consensus_v2::PayloadChunk {
            manifest_hash: HashOf::<consensus_v2::PayloadManifest>::from_untyped_unchecked(
                Hash::prehashed([0x65; 32]),
            ),
            index: 0,
            bytes: vec![0x66],
            sender: 0,
            signature: vec![0x67],
        }),
    ))
}

fn sample_v2_manifest() -> consensus_v2::PayloadManifest {
    consensus_v2::PayloadManifest {
        round: sample_v2_round(5, 7),
        subject: sample_v2_subject(),
        payload_size_bytes: 4,
        layout: consensus_v2::SumeragiV2GenesisContextParameters::recommended().da_layout,
        chunk_hashes: vec![Hash::new(b"body")],
        chunk_root: Hash::new(b"chunk-root"),
    }
}

fn v2_proposal_msg() -> iroha_core::NetworkMessage {
    let manifest = sample_v2_manifest();
    sumeragi_msg(BlockMessage::V2(ConsensusMessageV2::new(
        ConsensusMessageV2Payload::Proposal(consensus_v2::Proposal {
            round: manifest.round,
            proposer: 0,
            subject: manifest.subject,
            manifest,
            justification: consensus_v2::ProposalJustification::ParentCommit(
                consensus_v2::ParentCommitJustification { certificate: None },
            ),
            signature: vec![0x68],
        }),
    )))
}

fn v2_certified_body_response_msg() -> iroha_core::NetworkMessage {
    sumeragi_msg(BlockMessage::V2(ConsensusMessageV2::new(
        ConsensusMessageV2Payload::CertifiedBodyResponse(consensus_v2::CertifiedBodyResponse {
            request_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"irohad-certified-body-request",
            )),
            manifest: sample_v2_manifest(),
            body: b"body".to_vec(),
            responder: 0,
            signature: vec![0x69],
        }),
    )))
}

fn certified_merge_sidecar_control_messages() -> (
    iroha_core::NetworkMessage,
    iroha_core::NetworkMessage,
    iroha_core::NetworkMessage,
) {
    use iroha_core::merge_sidecar::{
        CERTIFIED_MERGE_SIDECAR_VERSION_V1, CertifiedMergeSidecarCloseAckV1,
        CertifiedMergeSidecarCloseV1, CertifiedMergeSidecarGenerationHintV1,
        CertifiedMergeSidecarMessage, CertifiedMergeSidecarServiceGenerationV1,
        CertifiedMergeSidecarStreamEpochV1,
    };

    let requester = PeerId::new(KeyPair::random().public_key().clone());
    let responder = PeerId::new(KeyPair::random().public_key().clone());
    let stream_epoch = CertifiedMergeSidecarStreamEpochV1(
        NonZeroU64::new(1).expect("sidecar control stream epoch is non-zero"),
    );
    let service_generation = CertifiedMergeSidecarServiceGenerationV1::INITIAL;
    let close_id = Hash::prehashed([0x6C; 32]);
    let close = iroha_core::NetworkMessage::CertifiedMergeSidecar(std::sync::Arc::new(
        CertifiedMergeSidecarMessage::Close(CertifiedMergeSidecarCloseV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            service_generation,
            stream_epoch,
            closed_through: 7,
            close_id,
            requester: requester.clone(),
            responder: responder.clone(),
        }),
    ));
    let ack = iroha_core::NetworkMessage::CertifiedMergeSidecar(std::sync::Arc::new(
        CertifiedMergeSidecarMessage::CloseAck(CertifiedMergeSidecarCloseAckV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            service_generation,
            stream_epoch,
            closed_through: 7,
            close_id,
            requester: requester.clone(),
            responder: responder.clone(),
        }),
    ));
    let hint = iroha_core::NetworkMessage::CertifiedMergeSidecar(std::sync::Arc::new(
        CertifiedMergeSidecarMessage::GenerationHint(CertifiedMergeSidecarGenerationHintV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            observed_generation: service_generation,
            current_generation: CertifiedMergeSidecarServiceGenerationV1(
                NonZeroU64::new(2).expect("sidecar control successor generation is non-zero"),
            ),
            observed_message_hash: Hash::new(b"sidecar control observed message"),
            hint_id: Hash::new(b"sidecar control generation Hint"),
            requester,
            responder,
        }),
    ));
    (close, ack, hint)
}

fn limited_msg() -> iroha_core::NetworkMessage {
    iroha_core::NetworkMessage::Health
}

fn sumeragi_v2_commit_certificate_request() -> BlockMessage {
    let requester = PeerId::new(KeyPair::random().public_key().clone());
    BlockMessage::V2(ConsensusMessageV2::new(
        ConsensusMessageV2Payload::CommitCertificateRequest(CommitCertificateRequest {
            protocol_version: PROTOCOL_VERSION,
            chain_id: "00000000-0000-0000-0000-000000000000"
                .parse()
                .expect("valid chain id"),
            context_id: HeightContextId(HashOf::from_untyped_unchecked(Hash::new(
                b"irohad-v2-context",
            ))),
            height: 9,
            requester,
            signature: vec![0xCC],
        }),
    ))
}

pub fn v2_vote_msg() -> iroha_core::NetworkMessage {
    sumeragi_msg(v2_vote_block_message())
}

fn retired_vrf_commit_msg() -> iroha_core::NetworkMessage {
    sumeragi_msg(BlockMessage::VrfCommit(
        iroha_data_model::block::consensus::VrfCommit {
            epoch: 9,
            commitment: [0x91; 32],
            signer: 1,
            bls_sig: vec![0x92],
        },
    ))
}

fn sample_lane_block_proposal() -> LaneBlockProposalV1 {
    let validator_set = vec![PeerId::new(KeyPair::random().public_key().clone())];
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_incarnation: Hash::new(b"irohad-lane-fixture-incarnation"),
        proposal_height: 5,
        previous_lane_block_height: 4,
        previous_lane_block_descriptor_hash: Some(Hash::prehashed([0x50; 32])),
        lane_block_height: 5,
        lane_block_view: 7,
        subject_hash: Hash::prehashed([0x51; 32]),
        payload_ownership_hash: Hash::prehashed([0x52; 32]),
        rbc_instance_hash: Hash::prehashed([0x53; 32]),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![Hash::prehashed([0x54; 32])],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set,
        validator_count: 1,
        min_quorum: 1,
        qc_mode_tag: "nexus:lane-block:test".to_owned(),
        descriptor_hash: Hash::prehashed([0x55; 32]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0x56; 32]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn sample_lane_executable_payload() -> LaneExecutablePayloadV1 {
    let origin_proposal = sample_lane_block_proposal();
    let producer = origin_proposal.descriptor.validator_set[0].clone();
    LaneExecutablePayloadV1 {
        version: 2,
        chain_id_hash: Hash::new(b"irohad-lane-payload-chain"),
        epoch: 3,
        origin_proposal,
        entrypoint_hashes: Vec::new(),
        entrypoints: Vec::new(),
        reservation_keys: Vec::new(),
        routing_plans: Vec::new(),
        native_amx_receipts: Vec::new(),
        payload_hash: Hash::new(b"irohad-lane-payload"),
        producer,
        producer_signature: vec![0xAA],
    }
}

fn sample_lane_block_new_view_body() -> LaneBlockNewViewBodyV1 {
    let proposal = sample_lane_block_proposal();
    let descriptor = &proposal.descriptor;
    LaneBlockNewViewBodyV1 {
        version: 1,
        chain_id_hash: Hash::new(b"irohad-lane-new-view-chain"),
        epoch: 3,
        lane_id: descriptor.lane_id,
        dataspace_id: descriptor.dataspace_id,
        lane_incarnation: descriptor.lane_incarnation,
        proposal_height: descriptor.proposal_height,
        lane_block_height: descriptor.lane_block_height,
        from_view: descriptor.lane_block_view,
        target_view: descriptor.lane_block_view + 1,
        locked_proposal_hash: proposal.proposal_hash,
        locked_descriptor_hash: descriptor.descriptor_hash,
        executable_payload_hash: Hash::new(b"irohad-lane-new-view-payload"),
        validator_set_hash_version: descriptor.validator_set_hash_version,
        validator_set_hash: descriptor.validator_set_hash,
        validator_count: descriptor.validator_count,
        min_quorum: descriptor.min_quorum,
        qc_mode_tag: descriptor.qc_mode_tag.clone(),
    }
}

fn sample_lane_block_new_view_vote() -> LaneBlockNewViewVoteV1 {
    LaneBlockNewViewVoteV1 {
        body: sample_lane_block_new_view_body(),
        signer: PeerId::new(KeyPair::random().public_key().clone()),
        bls_signature: vec![0xCC],
    }
}

fn sample_lane_block_new_view_certificate() -> LaneBlockNewViewCertificateV1 {
    LaneBlockNewViewCertificateV1 {
        body: sample_lane_block_new_view_body(),
        validator_set: vec![PeerId::new(KeyPair::random().public_key().clone())],
        signers_bitmap: vec![0b1],
        bls_aggregate_signature: vec![0xDD],
    }
}

fn sample_lane_block_vote(phase: Phase) -> iroha_core::lane_consensus::LaneBlockVoteV1 {
    let proposal = sample_lane_block_proposal();
    iroha_core::lane_consensus::LaneBlockVoteV1 {
        body: proposal.vote_body(phase),
        payload_availability_vote: None,
        signer: proposal.descriptor.validator_set[0].clone(),
        bls_signature: vec![0xAA],
    }
}

fn sample_lane_block_qc(phase: Phase) -> LaneBlockQcV1 {
    let proposal = sample_lane_block_proposal();
    LaneBlockQcV1 {
        body: proposal.vote_body(phase),
        validator_set_hash_version: proposal.descriptor.validator_set_hash_version,
        validator_set_hash: proposal.descriptor.validator_set_hash,
        validator_set: proposal.descriptor.validator_set.clone(),
        signers_bitmap: vec![0b1],
        bls_aggregate_signature: vec![0xBB],
        payload_availability_qc: None,
    }
}

fn lane_block_proposal_msg() -> iroha_core::NetworkMessage {
    sumeragi_msg(BlockMessage::LaneBlockProposal(sample_lane_block_proposal()))
}

fn lane_block_vote_msg(phase: Phase) -> iroha_core::NetworkMessage {
    sumeragi_msg(BlockMessage::LaneBlockVote(sample_lane_block_vote(phase)))
}

fn lane_block_qc_msg(phase: Phase) -> iroha_core::NetworkMessage {
    sumeragi_msg(BlockMessage::LaneBlockQc(sample_lane_block_qc(phase)))
}

fn torii_proxy_request_msg() -> iroha_core::NetworkMessage {
    iroha_core::NetworkMessage::ToriiProxyRequest(Box::new(ToriiProxyRequestV5 {
        schema_version: TORII_PROXY_REQUEST_VERSION_V5,
        request_id: Hash::prehashed([0x41; 32]),
        hop_count: 1,
        max_hops: 3,
        visited_peer_ids: Vec::new(),
        request: ToriiProxyRequestKindV4::Read(ToriiReadProxyRequestV1 {
            endpoint: ToriiReadEndpointV1::AccountsList,
            expected_route: ToriiRouteHintV1 {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            },
            path_args: Vec::new(),
            query_string: None,
            body: Vec::new(),
            response_format: ToriiProxyResponseFormatV1::Json,
        }),
    }))
}

fn torii_proxy_response_msg() -> iroha_core::NetworkMessage {
    iroha_core::NetworkMessage::ToriiProxyResponse(Box::new(ToriiProxyResponseV1 {
        schema_version: TORII_PROXY_RESPONSE_VERSION_V1,
        request_id: Hash::prehashed([0x42; 32]),
        response: ToriiProxyHttpResponseV1 {
            status_code: 200,
            headers: Vec::new(),
            body: Vec::new(),
        },
    }))
}
